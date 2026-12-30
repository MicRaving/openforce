// SPDX-License-Identifier: GPL-3.0-or-later
//! The game shell: one app, one window, a state machine (`docs/PLAN.md` B.5).
//!
//! ```text
//! Boot -> MainMenu -> CharCreate -> (Video) -> Loading -> InGame
//!            ^   ^         |                              |
//!            |   +- Back --+                              |
//!            +-------------- Esc -------------------------+      MainMenu --Exit--> Quit
//! ```
//!
//! * **Boot** reads the install's catalogues (`GameData.cff`, the job table, units, footprints),
//!   the UI strings and the installed expansions. Nothing plays at boot.
//! * **Video** is entered only when the campaign intro really plays, after the hero is created
//!   and before the world loads (UI-01-41): `videos\intro.bik` in the window (`intro.rs`: ffmpeg
//!   turns the Bink into H.264 (or AV1) + Opus streams, `openh264` (or `rav1d`) decodes, the
//!   audio goes to the default output; the picture fills the window). Any key or click skips it.
//!   Headless runs, `--no-intro`, a machine without ffmpeg and a `--load` skip it with a note.
//! * **MainMenu** is `sf-ui`'s original menu, drawn on the CPU and shown full-window, with the
//!   menu music (`sf-sound`, the main-menu music state).
//! * **CharCreate** is `sf-ui`'s character-creation screen (UI-01-21): name, school, attributes,
//!   or a character saved in the install's `save\CHAR`. Accept starts the campaign with the
//!   chosen avatar, Back returns to the menu. `--load` boots into a save and skips it.
//! * **Loading** shows a plain screen for one frame, then builds the world of
//!   `map/campaign/000_Greyfell.map`, the avatar (from the creation choices, FIG-STAT-T3), the
//!   live scene and Greyfell's scripts.
//! * **InGame** is the live view of `play.rs`: the fixed 10 Hz loop steps the world and then
//!   pumps the scripts (SCRIPT-01-08), and the sound listener follows the camera.
//!
//! In game the HUD (`sf-ui`, UI-01) is laid over the 3D view and a dialog with an NPC runs in the
//! bottom panel (DIALOG-01): the shell owns the sound system, so it plays the speech clips the
//! dialog asks for and tells the dialog when a clip is over (`Shell::dialog_audio`).
//!
//! The main menu's entries are all built: campaigns, free game, options and credits. Multiplayer has
//! no entry; its slot is the custom-campaigns list (MOD-02-16).
//!
//! The shell implements [`LiveApp`] for the window, and every transition is also reachable
//! without one ([`smoke`]), which is what the integration test drives.

use crate::args::Args;
use crate::ingame::{self, GameUi};
use crate::looting;
use crate::play::{self, Catalogs, Game, QuickAction};
use crate::rundir;
use crate::saves;
use sf_game::figure::figure_flags;
use sf_game::AvatarChoice;
use sf_gamesave::fresh::{retail_map_path, FreshInputs, FreshSpec, Overrides};
use sf_gamesave::platform::PlatformDump;
use sf_gamesave::SaveSession;
use sf_mod::MapSources;
use sf_render::{
    build_live_scene_with, err, run_live, ErrorKind, LiveApp, LiveArt, LiveButton, LiveEvent,
    LiveFrame, LiveKey, Scene, WindowOptions, R,
};
use sf_sound::{
    load_stream_library, CueKind, CueTable, Listener, MusicEvent, MusicState, SoundConfig,
    SoundSystem, Vec3, VfsLoader, VoiceId,
};
use sf_ui::main_menu::{self, MainMenuOptions};
use sf_ui::text::{FontSet, TagTexts, UiStrings};
use sf_ui::{
    AbilityNames, AddOns, AssetLoader, CharCreate, CharOutcome, CharWindow, DialogCmd, DirSource,
    Hud, InventoryPanel, MenuAction, QuestTexts, SaveLoadEvent, SaveLoadMode, SaveLoadWindow,
    Screen, Speaker, Viewport, VoiceStatus, CANVAS_HEIGHT, CANVAS_WIDTH,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use self::freegame::{FreeGameUi, FreeStart};
use self::mods::ModsUi;
use self::statistics::StatsUi;

mod audio;
mod creation;
pub(crate) use creation::{force_avatar_head, id_list};
mod cursor;
mod custom;
mod flow;
mod freegame;
pub(crate) mod hdmodels;
pub(crate) mod hdtextures;
mod heroes;
mod language;
mod loading;
mod menu;
mod mods;
pub(crate) mod normalmaps;
mod options;
mod pregame;
mod saving;
mod settings;
pub(crate) use settings::apply_graphics;
mod smoke;
mod statistics;
#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
mod freegame_rts_tests;
#[cfg(test)]
mod freegame_side_tests;
#[cfg(test)]
mod import_tests;
#[cfg(test)]
mod live_script_tests;
#[cfg(test)]
mod perf_tests;
mod thumb;
mod travel;
mod ui_art;
mod warm;
mod warmreset;

use self::creation::*;
pub use self::freegame::FreeOutcome;
use self::loading::*;
use self::menu::*;
pub use self::options::*;
use self::pregame::PregameUi;
use self::saving::SaveLoadUi;
use self::settings::OptionsUi;

pub(crate) mod lobby;
pub use self::lobby::MpOptions;

/// The LAN lobby's default UDP port when a scenario does not name one (`Net.Port`'s default).
pub(crate) const DEFAULT_MP_PORT: u16 = 25000;
pub use self::smoke::*;
use self::travel::{CloakLeg, Travel};
use self::warm::{WarmCreators, WarmScreens, Warmer};

#[path = "effects_smoke.rs"]
mod effects_smoke;
#[path = "feedback_smoke.rs"]
mod feedback_smoke;
#[path = "rts_smoke.rs"]
mod rts_smoke;
#[path = "spells_smoke.rs"]
mod spells_smoke;
#[path = "stress_smoke.rs"]
mod stress_smoke;
#[path = "tips_smoke.rs"]
mod tips_smoke;
#[path = "xp_smoke.rs"]
mod xp_smoke;

/// The campaign map the first flow starts.
pub const GREYFELL: &str = "map/campaign/000_Greyfell.map";
/// The map of the prologue (UI-01-41): started when "Skip Prologue" is left unchecked.
pub const TUTORIAL: &str = "map/campaign/tutorial.map";
/// The platform number Greyfell's scripts run as (the T-001 trace).
pub const GREYFELL_PLATFORM: u32 = 63;
/// The platform the prologue's map runs as: table 2052's row `Campaign\tutorial` (78, the
/// scripts in `script/P78`). The convention for a map whose row is missing.
pub const TUTORIAL_PLATFORM: u32 = 78;
/// The free game's hero template (PLAY-01-03 code 8): the first of
/// `figure_template\predefined\`. The predefined-hero panel (`predefined` on the creation screen)
/// picks another; a free game that does not pick one takes this template.
pub const FREE_GAME_TEMPLATE: &str = "pdm_01";
/// [`Shell::ui_sheet_cache`]'s slot: the key it was made for and the cache.
type SheetsHeld = std::sync::Arc<std::sync::Mutex<Option<(String, sf_ui::SheetCache)>>>;

/// The fonts the menu, the loading screen, the HUD and the dialog draw with.
const FONTS: &[u8] = &[6, 7, 8, 9];
/// The faces the HUD draws at window resolution: labels, the menu button and the resource amounts.
const HUD_FONTS: &[u8] = &[6, 7, 8, 9];
/// The Greyfell Captain: the first dialog of the T-001 trace (hero at (66,154) talks to the figure
/// at (68,151)).
pub const CAPTAIN_NPC: u32 = 3260;
/// Where the T-001 hero starts its walk to the Captain.
pub const T001_HERO_START: (u16, u16) = (62, 173);

/// Which game a menu click starts (PLAY-01-01): the three campaign slots are numbers that
/// select the start map, the starter kit, the save folder, the loading picture and the slot's
/// intro/extro. Free game is not a slot: it reuses slot 0's folder, plays no campaign movie
/// (UI-01-41) and names its saves after the map. Multiplayer has no single-player flow here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GameType {
    /// Slot 0, the Order of Dawn: `map\campaign\`, `save\`, `videos\intro`, `SK_ALL.des`.
    #[default]
    OrderOfDawn,
    /// Slot 1, the Breath of Winter: `map\campaign2\`, `save\campaign2\`, `videos\intro2`,
    /// `SK_all_addoncampaign.des`.
    BreathOfWinter,
    /// Slot 2, the Shadow of the Phoenix: `map\campaign3\` (P201 or P202 by the side,
    /// PLAY-01-09), `save\campaign3\`, `videos\intro3`, the character's own `PDC3_…` template.
    ShadowOfThePhoenix,
    /// Free game (the menu's tag 3): game kind 3, no starter kit, no intro.
    FreeGame,
}

impl GameType {
    /// The campaign slot (`CAppMenu+0x49C`), or `None` for the game kinds that are not slots.
    pub fn campaign_slot(self) -> Option<u8> {
        match self {
            GameType::OrderOfDawn => Some(0),
            GameType::BreathOfWinter => Some(1),
            GameType::ShadowOfThePhoenix => Some(2),
            GameType::FreeGame => None,
        }
    }

    /// The type a menu tag starts (`CAppMenu::ProcessState`, UI-01-14).
    pub fn from_campaign(campaign: sf_ui::Campaign) -> GameType {
        match campaign {
            sf_ui::Campaign::OrderOfDawn => GameType::OrderOfDawn,
            sf_ui::Campaign::BreathOfWinter => GameType::BreathOfWinter,
            sf_ui::Campaign::ShadowOfThePhoenix => GameType::ShadowOfThePhoenix,
        }
    }

    /// The game kind a map file belongs to, from the folder it lies in: a mod's or the install's
    /// `map/lanfreegame` is a free game, `map/campaign2` the Breath of Winter and `map/campaign3`
    /// the Shadow of the Phoenix; anything else (the base campaign's `map/campaign`, a project's
    /// own map) is the first campaign. Case and separator insensitive: the install mixes both.
    pub fn from_map_path(path: &std::path::Path) -> GameType {
        let text = path.to_string_lossy().replace('\\', "/").to_lowercase();
        let in_dir = |dir: &str| text.contains(&format!("/{dir}/"));
        if in_dir("lanfreegame") {
            GameType::FreeGame
        } else if in_dir("campaign2") {
            GameType::BreathOfWinter
        } else if in_dir("campaign3") {
            GameType::ShadowOfThePhoenix
        } else {
            GameType::OrderOfDawn
        }
    }

    /// The loading screen's picture index (UI-01-22): the slot number, 0 for the kinds that
    /// are not slots.
    pub fn loading_index(self) -> u8 {
        self.campaign_slot().unwrap_or(0)
    }

    /// The stem of the slot's intro movie (`videos\<stem>.bik`, PLAY-01-01's table); a free
    /// game plays none (UI-01-41).
    pub fn intro_stem(self) -> Option<&'static str> {
        match self {
            GameType::OrderOfDawn => Some("intro"),
            GameType::BreathOfWinter => Some("intro2"),
            GameType::ShadowOfThePhoenix => Some("intro3"),
            GameType::FreeGame => None,
        }
    }

    /// The stem of the slot's extro movie (PLAY-01-12); a free game has none.
    pub fn extro_stem(self) -> Option<&'static str> {
        match self {
            GameType::OrderOfDawn => Some("extro"),
            GameType::BreathOfWinter => Some("extro2"),
            GameType::ShadowOfThePhoenix => Some("extro3"),
            GameType::FreeGame => None,
        }
    }

    /// The save folder under OpenForce's own save root (PLAY-01-11): `save\` for slot 0 and
    /// free game, `save\campaign2\` for slot 1, `save\campaign3\` for slot 2.
    pub fn save_subdir(self) -> Option<&'static str> {
        match self {
            GameType::BreathOfWinter => Some("campaign2"),
            GameType::ShadowOfThePhoenix => Some("campaign3"),
            GameType::OrderOfDawn | GameType::FreeGame => None,
        }
    }

    /// The starter kit that names the new game's plan board and rune board (PLAY-01-07):
    /// `sk_all` for slot 0, `sk_all_addoncampaign` for slot 1; slot 2 takes the character's own
    /// template's plans and free game takes none.
    pub fn kit_stem(self) -> Option<&'static str> {
        match self {
            GameType::OrderOfDawn => Some("sk_all"),
            GameType::BreathOfWinter => Some("sk_all_addoncampaign"),
            GameType::ShadowOfThePhoenix | GameType::FreeGame => None,
        }
    }

    /// The item the SotP side grants (PLAY-01-09): 2814, the Phoenix Stone, for the Phoenix
    /// Gem; 3764, the Shadow Blade, for the Shadow Blade. `None` for the other game kinds.
    pub fn side_item(self, side: bool) -> Option<u16> {
        if self != GameType::ShadowOfThePhoenix {
            return None;
        }
        Some(if side { 3764 } else { 2814 })
    }

    /// The predefined template the created SotP hero is given (PLAY-01-09): the name builder
    /// turns the screen's kit index into `PDC3_<kit+1><side>.des`. The kit index is the school's
    /// **row on the create panel** (UI-01-21's `wizard, whitemagic, lightweapons, fighter,
    /// hybrid, mentalmagic, elementalmagic`, [`sf_game::avatar::Archetype::ALL`]), not the
    /// ability id: the ten templates' own `[Character]` builds map that order one to one
    /// (`01` black magic, `02` white, `03` light combat, `04` heavy combat, `05` ranged, `06`
    /// white and mental, `07` light and elemental; PLAY-01-23). `None` for the other game kinds
    /// and for an imported hero (start mode 3 takes no template).
    pub fn sotp_template_stem(self, school: u8, side: sf_ui::Side) -> Option<String> {
        if self != GameType::ShadowOfThePhoenix {
            return None;
        }
        let number = sf_game::avatar::Archetype::ALL
            .iter()
            .position(|a| a.school() == school)?
            + 1;
        Some(match side {
            sf_ui::Side::PhoenixGem => format!("pdc3_{number:02}p"),
            sf_ui::Side::ShadowBlade => format!("pdc3_{number:02}s"),
        })
    }
}

/// The states of the shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Boot,
    Video,
    MainMenu,
    CharCreate,
    /// The campaign's pre-game screen (`CUiMenuPreLoad`, UI-01-21): the first-start choices and
    /// the load list.
    PreGame,
    /// The free-game setup screen (UI-01-47).
    FreeGame,
    /// The options screen over the main menu (UI-01-26).
    Options,
    Loading,
    InGame,
    SaveLoad,
    /// The free game's end statistics (UI-01-91c).
    Statistics,
    /// The Mods page (MOD-OPT-01).
    Mods,
    Quit,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Boot => "Boot",
            Phase::Video => "Video",
            Phase::MainMenu => "MainMenu",
            Phase::CharCreate => "CharCreate",
            Phase::PreGame => "PreGame",
            Phase::FreeGame => "FreeGame",
            Phase::Options => "Options",
            Phase::Loading => "Loading",
            Phase::InGame => "InGame",
            Phase::SaveLoad => "SaveLoad",
            Phase::Statistics => "Statistics",
            Phase::Mods => "Mods",
            Phase::Quit => "Quit",
        }
    }
}

/// The `warm_step` value that means the menu's warm-up is over (J6): the boot warm-up frames
/// are excluded from the menu-click timings.
pub const WARM_DONE: u8 = 5;

/// The current thread's CPU time (user + kernel), when the platform offers it: the menu click
/// budget measures the work a frame or event does, not the time the scheduler kept it off a busy
/// machine (J6's note "20-85 ms is scheduling, not work"; flaky29). `None` falls back to wall time.
fn thread_cpu_time() -> Option<Duration> {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct FileTime {
            low: u32,
            high: u32,
        }
        extern "system" {
            fn GetCurrentThread() -> *mut core::ffi::c_void;
            fn GetThreadTimes(
                thread: *mut core::ffi::c_void,
                creation: *mut FileTime,
                exit: *mut FileTime,
                kernel: *mut FileTime,
                user: *mut FileTime,
            ) -> i32;
        }
        let (mut creation, mut exit, mut kernel, mut user) = (
            FileTime { low: 0, high: 0 },
            FileTime { low: 0, high: 0 },
            FileTime { low: 0, high: 0 },
            FileTime { low: 0, high: 0 },
        );
        let ok = unsafe {
            GetThreadTimes(
                GetCurrentThread(),
                &mut creation,
                &mut exit,
                &mut kernel,
                &mut user,
            )
        };
        if ok == 0 {
            return None;
        }
        let count = |t: &FileTime| (u64::from(t.high) << 32) | u64::from(t.low);
        let ticks = count(&kernel).saturating_add(count(&user));
        Some(Duration::from_nanos(ticks.saturating_mul(100)))
    }
    #[cfg(target_os = "linux")]
    {
        #[repr(C)]
        struct Timespec {
            sec: i64,
            nsec: i64,
        }
        extern "C" {
            fn clock_gettime(clock: i32, out: *mut Timespec) -> i32;
        }
        const CLOCK_THREAD_CPUTIME_ID: i32 = 3;
        let mut ts = Timespec { sec: 0, nsec: 0 };
        if unsafe { clock_gettime(CLOCK_THREAD_CPUTIME_ID, &mut ts) } != 0 {
            return None;
        }
        Some(Duration::new(
            u64::try_from(ts.sec).ok()?,
            u32::try_from(ts.nsec).ok()?,
        ))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

/// Milliseconds of work since `started` and `cpu_start`: thread CPU time when the platform
/// measures it, wall time otherwise.
fn work_elapsed_ms(started: Instant, cpu_start: Option<Duration>) -> f64 {
    match (thread_cpu_time(), cpu_start) {
        (Some(now), Some(at)) => now.saturating_sub(at).as_secs_f64() * 1000.0,
        _ => started.elapsed().as_secs_f64() * 1000.0,
    }
}

/// Whether `phase` is one of the menu screens the J6 click-timing check watches.
pub fn menu_phase(phase: Phase) -> bool {
    matches!(
        phase,
        Phase::MainMenu | Phase::PreGame | Phase::CharCreate | Phase::Options | Phase::SaveLoad
    )
}

/// What follows the Video state (`PLAY-01-12`): the intro's end loads the game; the credits'
/// and the extro's ends return to the menu, the extro first writing the end-of-session save.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoNext {
    /// The campaign intro: Video -> Loading (UI-01-41).
    Loading,
    /// The credits movie (the menu's tag 6, PLAY-01-12): Video -> MainMenu.
    Menu,
    /// The campaign end's extro (PLAY-01-12): the end-of-session save, then MainMenu.
    ExtroEnd,
}

/// How sound is produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioMode {
    /// The default output device; if none opens, the shell runs silent.
    Device,
    /// The mixer with no device (smoke runs): the music director still runs.
    Offline,
    /// No sound system at all.
    Off,
}

/// Where the tuning file comes from (round 47, `docs/MODS.md` 6).
///
/// The tuning file is the deeper layer than the options file: the numbers the code used to keep as
/// constants. A scenario run uses [`TuningSource::File`] on a file that does not exist, so the
/// machine's own user file can never change a capture that is compared with a golden.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum TuningSource {
    /// The player's file: `--tuning` absent, `%LOCALAPPDATA%\OpenForce\tuning.conf` (or
    /// `OPENFORCE_TUNING`).
    #[default]
    Default,
    /// A named file (`--tuning FILE`).
    File(PathBuf),
    /// No tuning file at all (`--no-tuning`): every key at its registry default.
    None,
}

/// What the shell is started with.
#[derive(Clone, Debug)]
pub struct ShellOptions {
    pub install: PathBuf,
    /// The unpacked tree (`SPELLFORCE_CORPUS`), when there is one; otherwise the install's own
    /// paks are mounted for the UI art and its loose files are the fallback ([`ui_loader`]).
    pub corpus: Option<PathBuf>,
    /// The map to start (default: Greyfell).
    pub map: Option<PathBuf>,
    /// Start the full game on this map at once (`--start-map`, the editor's Play): the same load a
    /// campaign or free-game start runs (the loading screen, the world, the map's Lua scripts, the
    /// HUD and the in-game menu), without the menus. The game kind comes from the map's folder
    /// ([`GameType::from_map_path`]).
    pub start_map: Option<PathBuf>,
    pub audio: AudioMode,
    pub border_scroll: bool,
    /// OpenForce's settings file (`--config`; default `Documents\OpenForce\openforce.cfg`).
    pub config: Option<PathBuf>,
    /// Where the tuning keys come from (`--tuning`, `--no-tuning`; `docs/MODS.md` 6).
    pub tuning: TuningSource,
    /// A folder of custom campaigns, listed besides `Documents\OpenForce\campaigns` (the
    /// scenarios' `set campaigns`; MOD-02-19).
    pub campaign_dir: Option<PathBuf>,
    /// Skip the terrain art (flat terrain, box figures): quick to load.
    pub art: bool,
    /// Start the campaign without waiting for a click (checks the window path unattended).
    pub autostart: bool,
    /// Join a LAN host at start (`--join-lan <addr:port>`, MODREPO-01-149): the game boots,
    /// opens the LAN join screen and connects to that address.
    pub join_lan: Option<String>,
    /// The multiplayer lobby's options (MP-01-19): host, join, the scenario's seat and team
    /// choices ([lobby::MpOptions]).
    pub mp: lobby::MpOptions,
    /// Start the prologue instead of Greyfell: the unattended run leaves "Skip Prologue"
    /// unchecked, so the new game is the tutorial map with the `FT_Tutorial` hero (UI-01-41).
    pub tutorial: bool,
    /// Smoke only: after the plain ticks, walk the hero to this NPC and run its dialog.
    pub talk: Option<u32>,
    /// Where the hero starts (`--hero X,Y`); default: the map's own avatar, or for a smoke talk the
    /// T-001 start (62,173).
    pub hero_at: Option<sf_game::Cell>,
    /// The hero's spell bar instead of the kit's (`--hero-spells ID,ID,..`; the scenarios'
    /// `set hero_spells`): spell ids in bar order.
    pub hero_spells: Option<Vec<u16>>,
    /// Smoke only: where captures go (`--run-dir`; default `.openforce-runs/smoke`).
    pub run_dir: Option<String>,
    /// A save to boot straight into (`--load FILE`); retail saves load too.
    pub load: Option<PathBuf>,
    /// Where F5 writes (`--save-dir`; default `Documents\OpenForce\SAVE`).
    pub save_dir: Option<PathBuf>,
    /// The folders the save and load lists read besides the save root (`--save-sources`): the
    /// original's own save folder and the install's `save\` by default, a scenario's save fixture
    /// when one is set (kb-r63c item 1), so a shared run reads copies and not the machine's files.
    pub save_sources: Option<Vec<PathBuf>>,
    /// Smoke only: save at this tick, then (with `reload`) load it back and continue.
    pub save_at: Option<u64>,
    /// Smoke only: reload the save made at `save_at` and compare with a straight run.
    pub reload: bool,
    /// Run without the map's Lua scripts (`--no-scripts`): the bare sim.
    pub no_scripts: bool,
    /// Smoke only: kill a monster with a loot table near the hero, loot it and report the items
    /// and coins (`--loot`).
    pub loot: bool,
    /// Smoke only: the feedback pass (hover, selection, box select, fight, loot windows) with
    /// captures (`--feedback`).
    pub feedback: bool,
    /// Smoke only: kill a few monsters, level the hero up and capture the experience bar and the
    /// character info page (`--xp`, FIG-STAT-T6).
    pub xp: bool,
    /// Smoke only: the RTS pass (`--rts`): claim the monument, make workers, gather, build one
    /// building, report the goods over time and capture the RTS panel (RTS-01).
    pub rts: bool,
    /// Smoke only: cast the hero's first spell at the nearest monster through the spell bar and
    /// the cast tool, again until it dies, and report the mana and the target's life
    /// (`--cast`).
    pub cast: bool,
    /// Smoke only: frame sequences of the Greyfell effects: the opening, Pain and Fire Burst,
    /// the Dark One's freeze (`--effects`, EFFECT-01).
    pub effects: bool,
    /// Smoke only: the 256-caster stress bench (`--stress`, perf-r38).
    pub stress: bool,
    /// Smoke only: run until the scripts move a quest, then report the quest book and capture the
    /// notice and the open quest page (`--quests`).
    pub quests: bool,
    /// Smoke only: capture the HUD over the 3D view at these window sizes (`--hud-shots
    /// 1920x1080,3840x2160`; a trailing `r` uncovers the whole map first).
    pub hud_shots: Vec<(u32, u32, bool)>,
    /// Smoke only: capture every page of the character window at the window size (`--charwin`).
    pub charwin: Option<(u32, u32)>,
    /// Smoke only: capture what the player sees at the end of the run (`--shot`), with the
    /// figure nearest the hero selected.
    pub shot: bool,
    /// Smoke only: run the opening cutscene, capture a frame every 2 s and write the camera per
    /// tick (`--cutscene`, CUTSCENE-01).
    pub cutscene: bool,
    /// The cloaked map change (CAMPAIGN-01-20 draft, review): a portal approach pans the camera
    /// in to the portal, the world fades into the veil, and the pull back out runs on the new
    /// map. Off by default (the review branch: only a scenario that asks for it runs cloaked).
    pub cloak: bool,
}

/// The files named for a font face: the engine reads an installation's loose copy before its
/// paks, and so does the corpus source ([`sf_ui::LooseOver`]).
const FONT_SHEETS: &str = "font_fonttable_";

/// The UI's art source: the unpacked corpus when the run has one (the lane fixtures and the
/// golden captures), else the installation itself - its loose files first, then its paks
/// ([`ui_art::InstallArt`]).
///
/// A shipped install is **both**: the paks hold the UI meshes and the small font sheets, the
/// loose `texture/` folder the large font sheets a tall window draws with, and neither source
/// alone covers it. Reading the install's folder alone found no mesh ("ui mesh not found", a
/// drop-in exe could not start); reading the paks alone found no large font, which broke every
/// window above 1200 pixels tall.
pub(super) fn ui_loader(install: &Path, corpus: Option<&Path>) -> AssetLoader {
    // The one route for a mod's UI layouts (`ui/layout/<screen>.json`, M-E8): every screen's
    // builder reads the registry this fills from the mod set, with or without a corpus.
    let mut tree = sf_io::vfs::Vfs::new();
    let set = sf_mod::ModSet::resolve(&sf_mod::mods_root(install));
    let _ = set.mount(&mut tree);
    for line in sf_ui::mod_layout::register_all(|path| tree.read_virtual(path).ok()) {
        eprintln!("spellforce: mod ui layout: {line}");
    }
    // A mod's whole-UI document (`ui/screens.json`, `sf_ui::mod_ui`): the HUD's elements and
    // scripted buttons. A mod without one changes nothing.
    for line in sf_ui::mod_ui::register_all(|path| tree.read_virtual(path).ok()) {
        eprintln!("spellforce: mod ui: {line}");
    }
    // A mod's corrections of OpenForce's own texts (`ui/text/own_text.json`, UI-01-324).
    for line in sf_ui::own_text::register_overrides(|path| tree.read_virtual(path).ok()) {
        eprintln!("spellforce: mod ui text: {line}");
    }
    art_loader(install, corpus)
}

/// The art source the HUD keeps for what it loads after its first frame (the spell icons of every
/// re-listed bar): the corpus when the run has one, else the install's loose files over its paks.
/// One source for all the loads, so a re-listed bar does not mount the paks again.
pub(super) fn shared_art(
    install: &Path,
    corpus: Option<&Path>,
) -> std::sync::Arc<dyn sf_ui::AssetSource + Send + Sync> {
    match corpus {
        Some(root) => std::sync::Arc::new(sf_ui::LooseOver::new(
            DirSource::new(root),
            install,
            FONT_SHEETS,
        )),
        None => match ui_art::InstallArt::new(install) {
            Some(source) => std::sync::Arc::new(source),
            None => std::sync::Arc::new(DirSource::new(install)),
        },
    }
}

/// A shared art source as a loader's source ([`shared_art`]).
pub(super) struct SharedArt(pub(super) std::sync::Arc<dyn sf_ui::AssetSource + Send + Sync>);

impl sf_ui::AssetSource for SharedArt {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.0.read(path)
    }

    fn overridden(&self, path: &str) -> bool {
        self.0.overridden(path)
    }

    fn copies(&self, path: &str) -> Vec<Vec<u8>> {
        self.0.copies(path)
    }
}

/// [`art_loader`]'s fonts-only source over a base built once ([`shared_art`]): the HUD's faces
/// load again on every window-height change and on a language switch, and building the install's
/// art source (mounting the paks) for each of those was a stutter on every resize (B3).
pub(super) fn font_loader(
    base: std::sync::Arc<dyn sf_ui::AssetSource + Send + Sync>,
    install: &Path,
) -> AssetLoader {
    const FONTS_ONLY: &str = "font_fonttable_";
    let folders: Vec<PathBuf> = sf_data::language::LANGUAGES
        .iter()
        .filter(|l| !l.font)
        .map(|l| language::overlay_dir(install, l.tag))
        .collect();
    AssetLoader::new(sf_ui::OverlaySource::new(
        SharedArt(base),
        folders,
        FONTS_ONLY,
    ))
}

/// A further loader over one built art source ([`shared_art`]), for a HUD window loaded on a
/// thread of its own: the same fonts overlay and HD sheets as [`art_loader`]'s.
pub(super) fn side_loader(
    base: std::sync::Arc<dyn sf_ui::AssetSource + Send + Sync>,
    install: &Path,
) -> AssetLoader {
    const FONTS_ONLY: &str = "font_fonttable_";
    let folders: Vec<PathBuf> = sf_data::language::LANGUAGES
        .iter()
        .filter(|l| !l.font)
        .map(|l| language::overlay_dir(install, l.tag))
        .collect();
    AssetLoader::new(sf_ui::OverlaySource::new(
        SharedArt(base),
        folders,
        FONTS_ONLY,
    ))
    .with_hd_sheets(hdtextures::ui_sheets())
}

/// The art source of [`ui_loader`] without the mod registration. The font sheets of a language
/// depot may sit in `<install>\languages\<tag>\texture\` (ours, LANG-01); the loader reads them
/// from there when neither the corpus nor the install holds them.
pub(super) fn art_loader(install: &Path, corpus: Option<&Path>) -> AssetLoader {
    const FONTS_ONLY: &str = "font_fonttable_";
    let folders: Vec<PathBuf> = sf_data::language::LANGUAGES
        .iter()
        .filter(|l| !l.font)
        .map(|l| language::overlay_dir(install, l.tag))
        .collect();
    let loader = match corpus {
        Some(root) => AssetLoader::new(sf_ui::OverlaySource::new(
            sf_ui::LooseOver::new(DirSource::new(root), install, FONT_SHEETS),
            folders,
            FONTS_ONLY,
        )),
        None => match ui_art::InstallArt::new(install) {
            Some(source) => {
                AssetLoader::new(sf_ui::OverlaySource::new(source, folders, FONTS_ONLY))
            }
            None => {
                eprintln!(
                    "spellforce: note: the install's paks are not mounted; reading loose files"
                );
                AssetLoader::new(sf_ui::OverlaySource::new(
                    DirSource::new(install),
                    folders,
                    FONTS_ONLY,
                ))
            }
        },
    };
    loader.with_hd_sheets(hdtextures::ui_sheets())
}

// SAFETY: see the type's documentation: the value is the sole owner of everything it holds.
unsafe impl<T> Send for Handoff<T> {}

/// The shell.
/// What followed a mouse release: the phase it led to, the milliseconds until the shell entered it
/// and until its first frame was drawn, and the longest frame in the 1.5 s after it
/// (menuperf-r59's click-to-phase measurement; `OPENFORCE_PROFILE=1` also prints the lines).
#[derive(Debug, Default, Clone)]
pub struct ClickProbe {
    at: Option<Instant>,
    pub entered: Option<(String, f64)>,
    pub visible: Option<f64>,
    pub max_frame_ms: f64,
}

pub struct Shell {
    options: ShellOptions,
    /// The start map the command line or the scenario named: a map change overwrites
    /// `options.map` with the map it arrived on, and leaving the game puts this back so a new
    /// game does not start on the last map travelled to.
    initial_map: Option<PathBuf>,
    phase: Phase,
    transitions: Vec<Phase>,
    boot: Option<Boot>,
    menu: Option<MenuUi>,
    /// The Custom Campaigns screen, while it is up over the main menu (MOD-02-17).
    custom_ui: Option<custom::CustomUi>,
    /// The custom campaign being played, while one is: its files overlay the install and its
    /// saves go to its own folder (MOD-02-20, MOD-02-21).
    custom: Option<custom::CustomStart>,
    /// The game variant (overhaul) being played, while one is (MOD-02-33): its data replaces the
    /// original's for the session, its saves go to their own folder.
    variant: Option<custom::VariantStart>,
    /// The original's boot data, kept while a variant's catalogues are in use; the main menu
    /// puts it back.
    stashed_boot: Option<Boot>,
    /// The campaign's pre-game screen, while it is up (`CUiMenuPreLoad`, UI-01-21). The screen
    /// is cached per slot; `pregame_up` says whether the player is inside its flow (so the
    /// creation screen's and the load list's Back return here).
    pregame: Option<PregameUi>,
    pregame_up: bool,
    /// The campaign screen's saved heroes (`heroes.rs`).
    pregame_heroes: heroes::Heroes,
    /// The worker that builds the pre-game screens ahead (J6) and what it finished.
    warmer: Option<Warmer>,
    warm_screens: WarmScreens,
    warm_creators: WarmCreators,
    /// The save/load windows built ahead, by mode (J6).
    warm_saveload: std::collections::HashMap<SaveLoadMode, (SaveLoadWindow, FontSet)>,
    /// The save rows parsed ahead, by folder (J6).
    warm_rows: std::collections::HashMap<Vec<PathBuf>, Vec<sf_ui::SaveRow>>,
    /// The folder sets the worker was already asked to parse (J6).
    rows_requested: std::collections::HashSet<Vec<PathBuf>>,
    /// Warm pre-game screens by slot whose hero is being put on (`false`) or is on (`true`)
    /// (pregame-r59, `Shell::prepare_warm_hero`).
    hero_prep: std::collections::BTreeMap<Option<u8>, bool>,
    /// The generation of the rows request per folder set: a save or a delete writes the folders,
    /// so a reply that was in flight then is stale and is dropped (round 48: the list after F5
    /// showed the empty rows parsed before the save).
    rows_stamp: std::collections::HashMap<Vec<PathBuf>, u64>,
    /// The save/load window the shell is waiting for (J6): a click asked for it while its rows
    /// were still being parsed.
    pending_saveload: Option<SaveLoadMode>,
    /// A screen the worker is building: the shell stays where it is until it arrives.
    pending_pregame: Option<Option<u8>>,
    /// The pre-game screen waits for its saved-games rows before the phase switches, so the
    /// screen never shows with an empty list (the owner's round-47 finding).
    pending_pregame_rows: bool,
    /// The pre-game screen's saved-games list the worker built ahead (round 47, item 13), until
    /// entering the screen installs it.
    warm_pregame_list: Option<Box<(SaveLoadWindow, FontSet)>>,
    /// The Custom Campaigns list the worker built ahead (MOD-02-16), until a click installs it.
    warm_custom: Option<custom::WarmCustom>,
    /// A click on Custom Campaigns waiting for the worker's list.
    pending_custom: bool,
    /// `DrwSound.lua`'s cue table has been read (once; see `load_battle_cues`).
    battle_cues_read: bool,
    /// Ctrl is held (the quickstart chord, Ctrl+Insert, in the main menu).
    ctrl_down: bool,
    /// A Ctrl+Insert quickstart is running: the unattended start creates the Black Magic / Death
    /// hero with all points on Intelligence and Wisdom, and skips the campaign intro (ours).
    quickstart: bool,
    pending_creator: Option<(sf_ui::Campaign, bool)>,
    /// Which step of the menu's warm-up has run (J6; see `Shell::next_frame`).
    warm_step: u8,
    /// A game took over and the menus' screens were let go ([`Shell::release_menu_art`]): the
    /// next visit to the main menu warms them again.
    menu_art_released: bool,
    /// The worst event and frame time seen while a menu screen was up (J6's check). The boot
    /// warm-up frames are excluded (the counters are only fed once it is over).
    menu_max_event_ms: f64,
    menu_max_frame_ms: f64,
    /// The latest mouse release and what followed it (menuperf-r59): the phase it led to and the
    /// time to that phase and to its first drawn frame, and the longest frame since.
    click_probe: ClickProbe,
    recent_frame_ms: std::collections::VecDeque<f64>,
    recent_event_ms: std::collections::VecDeque<f64>,
    /// How often a menu screen was built **on the window thread** (J6's structural check: the
    /// warmer and the deferred switch should make this 0 for a menu click series).
    menu_window_builds: u32,
    /// The creation screen, while it is up. Boxed, as are the game, the free-game screen and the
    /// hero preview (perf-r68): inline they made the shell 99 KB, and an unoptimised build keeps
    /// a copy of it in every frame that moves it (the debug shell smoke overflowed a 1 MB stack
    /// during Loading, 0xC00000FD).
    creator: Option<Box<CreatorUi>>,
    /// What the player chose there: the next fresh game's avatar.
    avatar: Option<AvatarChoice>,
    /// The running avatar's face and sex (the creation choice's, else the loaded save's record,
    /// FIG-STAT-07): the speech bank, the cutscene clock and the next save read it.
    hero_look: sf_render::HeroLook,
    /// The new game starts the tutorial (the "Skip Prologue" box was left unchecked, UI-01-41).
    tutorial: bool,
    /// The hero the player created on the creation screen while the prologue runs as its own
    /// avatar (`FT_Tutorial.des`, Tahira): the campaign continues with this hero when the
    /// prologue's map is left (PLAY-01-17). `None` outside a prologue start.
    prologue_avatar: Option<AvatarChoice>,
    /// Which game the menu chose (PLAY-01-01): the campaign slot or the free game.
    game_type: GameType,
    /// The SotP side the creation screen's toggles hold (PLAY-01-09): `false` is the Phoenix
    /// Gem (P201, the `p` templates), `true` the Shadow Blade (P202, the `s` ones).
    sotp_side: bool,
    /// The SotP template the created hero is given (`figure_template\predefined\` stem,
    /// PLAY-01-09); an imported hero takes none (start mode 3).
    /// The predefined heroes of the predefined panel, in the engine's order (pds_01..03):
    /// the stem and the panel's summary. `None` until the panel first opens.
    predefined: Option<Vec<(String, sf_ui::charcreate::PredefinedHero)>>,
    /// The stem of the template a predefined start starts from (round 47, item 12).
    start_template: Option<String>,
    /// The session's kit words (`GameInfo+0x21C/+0x220`, UI-01-305): written into a
    /// save's game-start data and read back on a load; the auto-set's build.
    hero_kit: sf_gamesave::fresh::GameKit,
    /// The creation screen was asked for the predefined panel while it was still being built
    /// (the click does not block); the flag applies the panel once it is installed.
    pending_predefined: bool,
    sotp_template: Option<String>,
    /// The hero came from a saved character (the import path, PLAY-01-10): no starter kit and
    /// no tutorial apply to it.
    imported: bool,
    /// The avatar read from the original game's files when imported (SAVE-01-I1).
    import_carry: Option<std::sync::Arc<crate::saves::ImportedAvatar>>,
    /// What follows the Video state when the movie ends or is skipped (UI-01-41, PLAY-01-12):
    /// the intro loads the game, the credits and the extro return to the menu.
    video_next: VideoNext,
    sound: Option<SoundSystem>,
    /// The message clips the mount carried when the sound started (file stems of
    /// `sound/speech/messages/`): the bank the mod voices check a line against (SOUND-01-MODS).
    speech_bank: Option<BTreeSet<String>>,
    /// The mixer is advanced but not rendered (`OPENFORCE_SOUND_OFF=1`, ours, simcore-r46).
    sound_renders_off: bool,
    /// Whether the window has the focus (a `LiveEvent::Focus` says so). The mixer's master gain
    /// follows it every frame, so an event that arrived before the sound system existed, or while
    /// it was being rebuilt, cannot leave the game muted (audio17).
    window_focused: bool,
    /// The speech line whose decode runs on the cue thread (PERF-01-FIRST-61).
    voice_pending: Option<String>,
    /// The speech of the tutorial's box (UI-01-361), and its tag while it is decoded.
    info_voice: Option<VoiceId>,
    info_pending: Option<String>,
    /// The last voice counters logged under `OPENFORCE_PROFILE` (PERF-01-FIRST-61).
    voice_stats_logged: sf_sound::mixer::VoiceStats,
    /// The fight track asked for and the tracks it is picked from (SOUND-01-52).
    fight_music: sf_sound::variety::FightMusic,
    /// The `battle_*` cues of `DrwSound.lua`, for the fighting sounds (SOUND-01).
    battle_cues: CueTable,
    /// The names of the fighting sounds played (the smoke run reports them).
    battle_played: Vec<String>,
    /// Every cue the shell played, oldest first (the scenario log prints it).
    sounds_played: Vec<String>,
    /// How often each footstep cue was asked for (SOUND-01-47), for the scenario log.
    step_cues: BTreeMap<String, u32>,
    /// Footsteps played (counted, not logged: a walk repeats the same cue).
    steps_played: u32,
    /// Sound failures already printed, so a missing file is reported once by name.
    sound_notes: BTreeSet<String>,
    /// The ambience loops playing now, by cue: `(voice, place)`.
    ambient_voices: BTreeMap<String, (VoiceId, Option<[f32; 3]>)>,
    /// The speech clip of the dialog turn that is running.
    voice: Option<VoiceId>,
    game: Option<Box<Game>>,
    /// The frame's number on the window thread (the commands' recording stamp).
    frame_no: u64,
    /// The scene the window must switch to before its next frame.
    pending_scene: Option<Scene>,
    /// The pre-game screen's picture is being drawn on the warm worker (perf-r48): the screen and
    /// its list are lent there, and the phase switches when the frame comes back.
    pending_pregame_picture: bool,
    /// The pre-game screen's list and rows are ready: the next frame installs them and hands the
    /// picture to the worker (never the click's event handler).
    pending_pregame_ready: bool,
    /// The map's scene is handed to the window and its textures are still uploading: the loading
    /// screen stays up until the window reports [`LiveApp::scene_uploaded`] (PERF-01-SCENE-47).
    /// The window uploads in slices so the screen keeps its frames.
    awaiting_scene: bool,
    /// The scene the shell is waiting for was handed to the window ([`Shell::take_scene`]): only
    /// *that* scene's [`LiveApp::scene_uploaded`] ends the wait. A report for a scene the shell
    /// left behind (the empty scene of a map change, a hand-over still in flight for the map just
    /// left) must not end it and enter the game with no world (PERF-01-SCENE-47).
    scene_handed_for_wait: bool,
    loading_shown: bool,
    /// Build the game on a worker thread while the window keeps pumping (the windowed run only;
    /// the headless smoke builds in line so its steps stay exactly as they were).
    async_load: bool,
    /// The worker that builds the game, while Loading waits on it.
    load_job: Option<std::sync::mpsc::Receiver<LoadResult>>,
    /// The HD sheet cache of the HUD builds and what it was made for
    /// ([`Shell::ui_sheet_cache`]); the loading worker's shell shares it.
    ui_sheets: SheetsHeld,
    /// Which scripts solve which quest, per mounted file set (HINTS-01-04).
    quest_scan: sf_scriptapi::questmaps::SolveCache<(
        std::path::PathBuf,
        Option<std::path::PathBuf>,
        String,
    )>,
    /// The save the running game came from: it carries what the world does not model, so F5 can
    /// write the world back into it. A fresh game has none.
    session: Option<SaveSession>,
    /// A map change in progress: the destination and the player's carried state
    /// (CAMPAIGN-01-18).
    travel: Option<Travel>,
    /// The platform dumps of the maps this campaign has visited, by map stem
    /// (CAMPAIGN-01-08/-09): a revisit overlays the map's dump on its fresh `.map`, and OpenForce
    /// saves carry the set in their `0x1B5A` trailer (SAVE-01-T8).
    dumps: BTreeMap<String, PlatformDump>,
    /// The global build queue of every map the player left, by map stem (bqueue21, ours): the
    /// plans wait there until the player comes back, and a save carries them in the
    /// application's record (`shell::saving`).
    plan_stash: BTreeMap<String, crate::play::PlanRecord>,
    /// The tick a loaded game resumed at (`None` for a fresh game or a map change): a save with
    /// no tick since keeps the dumps the save itself came with (SAVE-01-T8).
    loaded_tick: Option<u64>,
    /// The player name quicksaves carry (the loaded save's, else `OpenForce`).
    player: String,
    /// The running hero's display name (the save's, the prologue's "Tahira", the creation screen's);
    /// empty before a game and when the load resolved none.
    hero_name: String,
    cursor: (f32, f32),
    /// The menu screens' cursor picture, loaded on first use (the inner `None`: no art).
    menu_cursor_art: Option<Option<std::sync::Arc<sf_render::CursorImage>>>,
    /// The screen picture with the composed cursor of the last frame (a scenario run).
    menu_cursor_composed: cursor::Composed,
    /// Whether the last frame was a menu screen's with the game's cursor on it.
    menu_cursor_on: bool,
    last_frame: Instant,
    exit: bool,
    /// Where the windowed run may cache the intro's streams (`None`: the intro is skipped).
    intro_cache: Option<PathBuf>,
    /// The campaign's extro, converting in the background from the campaign's start so it opens
    /// at once when the campaign ends (VID-1). Dropping it cancels the conversion.
    extro_prefetch: Option<(String, crate::intro::Prefetch)>,
    /// The campaign's intro, converting in the background from the menu's campaign click so it
    /// opens at once after character creation instead of spending ~47 s on its first conversion
    /// (VID-1, video21). Dropping it cancels the conversion.
    intro_prefetch: Option<(String, crate::intro::Prefetch)>,
    /// A movie that could not play for want of a converted pair and of ffmpeg: said on the HUD
    /// once the game is up (FEATURE-005), so a first run without either is not a silent skip.
    movie_notice: Option<String>,
    /// The start menu has opened once in this run (the greeting's own latch, SOUND-01-56).
    menu_greeted: bool,
    /// The intro while the Video state runs.
    intro: Option<crate::intro::Intro>,
    /// The A/V offset of the last finished intro movie (mean, mean absolute, max absolute,
    /// samples), so the drift probe still reads it after the movie ended.
    last_video_av_offset: Option<(f64, f64, f64, u64)>,
    /// The last whole music second logged during a measuring run of the intro.
    music_logged: i64,
    /// The faces the full-window screens draw with, loaded for this window height.
    ui_fonts: Option<(u32, FontSet)>,
    /// The loading screen and its last window-sized image.
    loading_ui: Option<LoadingUi>,
    /// The between-maps overlay (CAMPAIGN-01-06): the thin bar and the destination's name over
    /// the frozen map being left.
    travel_bar: Option<TravelBarState>,
    /// The cloaked map change's leg (CAMPAIGN-01-20 draft), when one runs: the pan, the freeze
    /// under the veil while Loading builds, or the pull back out on the new map.
    cloak: Option<CloakLeg>,
    /// When the cloak's map change began (the pan's first frame): the wall time the whole
    /// presented transition takes, panned and frozen, for the cost table (CAMPAIGN-01-20).
    cloak_since: Option<Instant>,
    /// The last build's load phases, ms, as the probe and the log read them (the review's
    /// CAMPAIGN-01-20 phase table).
    last_load_phases: Vec<(String, f64)>,
    /// When the player clicked the campaign button (campload-r46): the start-flow profile lines
    /// report each milestone's ms since it, and the first frame with the avatar clears it.
    campaign_started_at: Option<Instant>,
    /// The last cloaked map change's wall cost, ms (CAMPAIGN-01-20): the pan's and the whole
    /// presented transition's (pan + freeze), as the probe and the log read them.
    last_cloak_pan_ms: f64,
    last_cloak_total_ms: f64,
    /// Whether the frame the shell presented last came from the running game (the freeze's
    /// close-up or the morph's pull back out) rather than the plain loading screen. The probe
    /// reads it while a cloak leg runs: the loading screen must not flash between the freeze
    /// and the game (CAMPAIGN-01-20, round 63).
    presented_game_frame: bool,
    /// Frames shown as the plain loading screen while a cloak leg was running (a flash between
    /// the freeze and the game; the scenario probe reads it, expected 0).
    cloak_flash_frames: u32,
    /// The last frame of the map being left, shown frozen under the bar while the next map is
    /// built. A clone of the frame the window last drew (avatar and HUD included).
    frozen_frame: Option<LiveFrame>,
    /// The camera of the previous in-game frame: the arrival frame's own camera can be a transient
    /// (a cutscene hand-over), so the frozen world uses the last steady one.
    last_camera: Option<sf_render::Camera>,
    /// The settings (OpenForce's file) and the options screen of the main menu.
    settings: sf_ui::Settings,
    /// The rules the tuning layers resolved (mod-layer values only; `docs/MODS.md` 6.2) and the
    /// mods they came from, handed to every world the shell builds.
    tuning_rules: sf_game::Rules,
    tuning_mods: Vec<String>,
    /// This install's data identity for the join handshake - `data/gamedata.cff` and
    /// `data/jobdata.des` hashed whole (NET-01-01), computed once per lobby and kept.
    data_identity: Option<(u64, u64)>,
    options_ui: Option<OptionsUi>,
    /// The language state of the sound and the screens (ours, LANG-01).
    lang: language::LangState,
    /// The free-game setup screen, while it is up (UI-01-47), the map list read from the
    /// install (once), its folder, what Start handed over and how the game ended.
    free_ui: Option<Box<FreeGameUi>>,
    /// The LAN lobby's network state (MP-01-19), while the free-game screen hosts or joins.
    pub(crate) lobby: Option<lobby::LobbyNet>,
    /// A LAN refresh scan running on its own thread; the screen polls the channel each frame
    /// instead of blocking the window thread while a loaded host takes its time to answer.
    lan_refresh: Option<lobby::LanRefresh>,
    /// A checkpoint the shell is loading as a multiplayer session (MP-01-21): the session's
    /// socket and roster, the epoch the loaded world starts, and the file the bytes were
    /// written to (removed once the game runs).
    pub(crate) mp_attach: Option<lobby::MpAttach>,
    /// The owner this window controls in the checkpoint it loads (`None`: the save's own hero).
    pub(crate) mp_resume_me: Option<u16>,
    /// The human players' hero cards of the checkpoint being loaded (MP-01-21).
    pub(crate) mp_cards: std::collections::BTreeMap<u16, sf_net::hero::HeroCard>,
    /// The free game's end statistics panel.
    stats_ui: Option<StatsUi>,
    /// The Mods page and the phase it returns to.
    mods_ui: Option<ModsUi>,
    mods_return: Phase,
    /// Boot recovery notes + hot-add notes, attached to every [`sf_mod::ModSet`] the shell builds
    /// (`ModSet::notes()`, MODREPO-01-88).
    mod_set_notes: Vec<String>,
    /// The poll of `pending-apply.json` and the mod apply banner (MODREPO-01-121..-123).
    mods_apply: crate::pending::ModsApply,
    /// The mod apply banner's kept picture: (w, h, text, hot notice only, frame).
    mods_banner_cache: Option<(
        u32,
        u32,
        String,
        bool,
        std::sync::Arc<sf_render::gpu::Frame>,
    )>,
    /// The hot-add watcher: the state.json serial last seen, the mounted set (MODREPO-01-121).
    hot: mods::HotMods,
    /// The LAN mod warning screen (owner 2026-12-20, MODREPO-01-141), when it is up.
    lanmods: Option<mods::LanModsUi>,
    free_maps: Vec<sf_ui::MapEntry>,
    free_dir: Option<PathBuf>,
    /// The folder of each free-game map that comes from a mod, by file stem (the install's maps live
    /// in ree_dir).
    free_map_dirs: std::collections::BTreeMap<String, PathBuf>,
    free_start: Option<FreeStart>,
    free_outcome: Option<FreeOutcome>,
    /// The win test is armed once a hostile neutral was seen (ours, unverified).
    free_armed: bool,
    /// The team slots of a lobby's game that have had their end, a bit each (the engine's
    /// latch at `+0x4FC`, `0x00593C40`); cleared with a new game, not saved.
    free_teams_out: u8,
    /// The human peers whose `0x1B93` "A player has been defeated" line has been posted (the
    /// engine's per-row latch `+0x1E`); cleared with a new game, not saved.
    free_fell: std::collections::BTreeSet<u16>,
    /// Whether the first pass has seeded `free_fell` without posting: the engine's trigger sets its
    /// table up on its first pass and returns before any line.
    free_fell_started: bool,
    /// The map and hero start the process was launched with: a free game's Start overrides the
    /// options, the menu puts these back.
    launch_map: Option<PathBuf>,
    launch_hero_at: Option<sf_game::Cell>,
    /// The save/load window, while it is up.
    saveload: Option<SaveLoadUi>,
    /// The save screenshot: the in-game frame drawn just before a menu opened, squeezed to
    /// 128 x 128 BGR (`shell/thumb.rs`); the opening event waits one frame for it.
    thumb: Option<Vec<u8>>,
    /// A debug screenshot the window is asked to write (the next presented frame; `settings.rs`).
    screenshot: Option<PathBuf>,
    thumb_pending: bool,
    /// Frames left to wait for the read-back's bytes after the window was asked for them (they
    /// arrive a frame or more later: the held key is handled only once they did, `shell/thumb.rs`).
    thumb_awaiting: u8,
    thumb_replaying: bool,
    /// The HUD's Menu button was clicked: the menu opens once the read-back landed.
    thumb_menu: bool,
    thumb_deferred: Option<(LiveEvent, (u32, u32))>,
    /// A pending open request from the in-game menu.
    saveload_request: Option<SaveLoadMode>,
    /// The request has had its frame; the next menu-less game frame is the one to freeze.
    saveload_armed: bool,
    /// The last in-game frame, for freezing behind a modal.
    last_game_frame: Option<LiveFrame>,
    /// The hero preview the warm-up builds on a worker (perf3-r68): its art, its GPU view, the
    /// default hero and its first draws. `make_preview` takes it (waiting if it is not done).
    preview_job: Option<std::sync::mpsc::Receiver<Result<Box<CreatorPreview>, String>>>,
    /// The hero preview could not be built (no art, no GPU): later screens do not retry it.
    preview_failed: bool,
    /// The hero preview kept across creation opens (`J6`): its pipelines are built once.
    preview_cache: Option<Box<CreatorPreview>>,
    /// The hero of the screen image just drawn, as a patch over it (see `LiveFrame::image_patch`).
    image_patch: Option<sf_render::ImagePatch>,
    /// The options screen was asked of the warm worker.
    options_warm_asked: bool,
    /// The window size of the last event or frame.
    last_viewport: (u32, u32),
    /// The updater's game-side half: the background check, the apply helper, the menu banner
    /// (`crate::pending`). Idle until [`Shell::start_updates`] (a real player's start).
    pub(crate) pending: crate::pending::PendingUpdates,
    /// The pending banner's kept picture: (width, height, text, picture). One per window size and
    /// line, so a static menu uploads it once and never allocates a window-sized surface a frame.
    banner_cache: Option<(u32, u32, String, std::sync::Arc<sf_render::gpu::Frame>)>,
    /// A message the main menu shows over its picture until the player clicks: the sentence
    /// of an end-of-session save that failed (PLAY-01-12; the original posts its "Save failed..."
    /// dialog there, `0x00599DB0` -> `0x005839B0`).
    menu_notice: Option<String>,
    /// The menu notice's kept picture: (width, height, text, picture), as the banner's.
    menu_notice_cache: Option<(u32, u32, String, std::sync::Arc<sf_render::gpu::Frame>)>,
}

impl Shell {
    pub fn new(options: ShellOptions) -> Self {
        Self {
            initial_map: options.map.clone(),
            launch_map: options.map.clone(),
            launch_hero_at: options.hero_at,
            options,
            phase: Phase::Boot,
            transitions: vec![Phase::Boot],
            boot: None,
            menu: None,
            custom_ui: None,
            custom: None,
            variant: None,
            stashed_boot: None,
            pregame: None,
            pregame_up: false,
            pregame_heroes: heroes::Heroes::default(),
            warmer: None,
            warm_screens: WarmScreens::new(),
            warm_creators: WarmCreators::new(),
            warm_saveload: std::collections::HashMap::new(),
            warm_rows: std::collections::HashMap::new(),
            rows_requested: std::collections::HashSet::new(),
            hero_prep: std::collections::BTreeMap::new(),
            rows_stamp: std::collections::HashMap::new(),
            pending_saveload: None,
            warm_pregame_list: None,
            warm_custom: None,
            pending_custom: false,
            battle_cues_read: false,
            pending_pregame: None,
            pending_pregame_rows: false,
            ctrl_down: false,
            quickstart: false,
            pending_creator: None,
            warm_step: 0,
            menu_art_released: false,
            menu_max_event_ms: 0.0,
            menu_max_frame_ms: 0.0,
            click_probe: ClickProbe::default(),
            recent_frame_ms: std::collections::VecDeque::new(),
            recent_event_ms: std::collections::VecDeque::new(),
            menu_window_builds: 0,
            creator: None,
            avatar: None,
            hero_look: sf_render::HeroLook::default(),
            tutorial: false,
            prologue_avatar: None,
            game_type: GameType::default(),
            sotp_side: false,
            predefined: None,
            start_template: None,
            hero_kit: Default::default(),
            pending_predefined: false,
            sotp_template: None,
            imported: false,
            import_carry: None,
            video_next: VideoNext::Loading,
            sound: None,
            speech_bank: None,
            sound_renders_off: false,
            window_focused: true,
            voice_pending: None,
            info_voice: None,
            info_pending: None,
            voice_stats_logged: sf_sound::mixer::VoiceStats::default(),
            fight_music: sf_sound::variety::FightMusic::default(),
            step_cues: BTreeMap::new(),
            battle_cues: CueTable::default(),
            battle_played: Vec::new(),
            sounds_played: Vec::new(),
            steps_played: 0,
            sound_notes: BTreeSet::new(),
            ambient_voices: BTreeMap::new(),
            voice: None,
            game: None,
            frame_no: 0,
            pending_scene: None,
            pending_pregame_picture: false,
            pending_pregame_ready: false,
            awaiting_scene: false,
            scene_handed_for_wait: false,
            loading_shown: false,
            async_load: false,
            load_job: None,
            ui_sheets: Default::default(),
            quest_scan: Default::default(),
            session: None,
            travel: None,
            dumps: BTreeMap::new(),
            plan_stash: BTreeMap::new(),
            loaded_tick: None,
            campaign_started_at: None,
            player: saves::DEFAULT_PLAYER.to_string(),
            hero_name: String::new(),
            cursor: (0.0, 0.0),
            menu_cursor_art: None,
            menu_cursor_composed: cursor::Composed::default(),
            menu_cursor_on: false,
            last_frame: Instant::now(),
            exit: false,
            intro_cache: None,
            extro_prefetch: None,
            intro_prefetch: None,
            movie_notice: None,
            menu_greeted: false,
            intro: None,
            last_video_av_offset: None,
            music_logged: -1,
            ui_fonts: None,
            loading_ui: None,
            travel_bar: None,
            cloak: None,
            cloak_since: None,

            last_load_phases: Vec::new(),
            last_cloak_pan_ms: 0.0,
            last_cloak_total_ms: 0.0,
            presented_game_frame: false,
            cloak_flash_frames: 0,
            frozen_frame: None,
            last_camera: None,
            settings: sf_ui::Settings::defaults(),
            tuning_rules: sf_game::Rules::default(),
            tuning_mods: Vec::new(),
            data_identity: None,
            options_ui: None,
            lang: language::LangState::default(),
            free_ui: None,
            lobby: None,
            lan_refresh: None,
            mp_attach: None,
            mp_resume_me: None,
            mp_cards: std::collections::BTreeMap::new(),
            stats_ui: None,
            mods_ui: None,
            mods_return: Phase::MainMenu,
            mod_set_notes: Vec::new(),
            mods_apply: crate::pending::ModsApply::idle(),
            mods_banner_cache: None,
            hot: mods::HotMods::default(),
            lanmods: None,
            free_maps: Vec::new(),
            free_dir: None,
            free_map_dirs: std::collections::BTreeMap::new(),
            free_start: None,
            free_outcome: None,
            free_armed: false,
            free_teams_out: 0,
            free_fell: std::collections::BTreeSet::new(),
            free_fell_started: false,
            saveload: None,
            thumb: None,
            screenshot: None,
            thumb_pending: false,
            thumb_awaiting: 0,
            thumb_replaying: false,
            thumb_menu: false,
            thumb_deferred: None,
            saveload_request: None,
            saveload_armed: false,
            last_game_frame: None,
            preview_job: None,
            preview_failed: false,
            preview_cache: None,
            image_patch: None,
            options_warm_asked: false,
            last_viewport: (1280, 720),
            pending: crate::pending::PendingUpdates::idle(),
            banner_cache: None,
            menu_notice: None,
            menu_notice_cache: None,
        }
    }

    /// The updater's background check and helper: only a real player's start begins them (a
    /// scenario, a test and a headless run stay idle).
    pub fn start_updates(&mut self) {
        self.pending = crate::pending::PendingUpdates::start(Some(&self.options.install));
    }

    /// Let the Video state play the intro, caching its streams in `dir`. Only the windowed run
    /// calls this; without it the state skips the intro.
    pub fn enable_intro(&mut self, dir: PathBuf) {
        self.intro_cache = Some(dir);
    }

    /// Pictures the running intro movie has put on screen so far, or `None` when no movie runs.
    ///
    /// A first play converts the pair before the first picture (minutes with libaom), so a
    /// scenario that wants the movie on screen waits for this rather than for the phase.
    pub fn video_shown(&self) -> Option<u64> {
        self.intro.as_ref().map(crate::intro::Intro::shown)
    }

    /// The running intro movie's picture-to-audio offset so far, in milliseconds: the mean,
    /// the mean absolute, the max absolute and the sample count (the drift probe), or the last
    /// finished movie's once it ended; `None` when no movie has run.
    pub fn video_av_offset(&self) -> Option<(f64, f64, f64, u64)> {
        self.intro
            .as_ref()
            .map(crate::intro::Intro::av_offset_ms)
            .or(self.last_video_av_offset)
    }

    /// The running intro movie's audio clock: its state (0 pending, 1 running, 2 ended, 3
    /// none) and its position in milliseconds, or `None` when no movie runs.
    pub fn video_audio_probe(&self) -> Option<(u8, u64)> {
        self.intro.as_ref().map(crate::intro::Intro::audio_probe)
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Every state entered so far, in order.
    pub fn transitions(&self) -> &[Phase] {
        &self.transitions
    }

    pub fn game(&self) -> Option<&Game> {
        self.game.as_deref()
    }

    /// The options a warm batch applies a scenario's `set` lines to before it rebuilds the game
    /// (`docs/TESTING.md`, "Warm runner"): the process' own (its `--scenario` flags), so the
    /// scenario that runs adds its `set` lines to them and never to the previous one's.
    pub(crate) fn options_clone_for_warm(&self) -> ShellOptions {
        self.options.clone()
    }

    /// Install the options a warm scenario's `set` lines were applied to.
    pub(crate) fn set_options_for_warm(&mut self, options: ShellOptions) {
        self.options = options;
    }

    /// The running game, for the scenario driver's fast-forward.
    pub(crate) fn game_mut(&mut self) -> Option<&mut Game> {
        self.game.as_deref_mut()
    }

    /// The save/load window, while it is up.
    pub(crate) fn save_load_window(&self) -> Option<&sf_ui::SaveLoadWindow> {
        self.saveload.as_ref().map(|u| &u.window)
    }
    /// The cues the shell played, oldest first (the scenario log prints them).
    pub fn sounds_played(&self) -> &[String] {
        &self.sounds_played
    }

    /// The files the sound system decoded, `kind:name:format` (`opus` or `mp3`), oldest first:
    /// the proof a cue played from its converted file (`print sound`).
    pub fn sound_sources(&self) -> Vec<String> {
        self.sound
            .as_ref()
            .map(SoundSystem::loaded_sources)
            .unwrap_or_default()
    }

    /// The `Channels` 3D voice cap in force, of the running sound system (`None` without one).
    pub fn sound_voice_cap(&self) -> Option<usize> {
        self.sound.as_ref().and_then(SoundSystem::world_voice_cap)
    }

    /// The 2-D sample pool's size in force (the Miles budget's half, `0x00954930`).
    pub fn sound_flat_voice_cap(&self) -> Option<usize> {
        self.sound.as_ref().map(SoundSystem::flat_voice_cap)
    }

    /// The two sample pools' occupancy, `(3D, 2D)` (music streams are in neither).
    pub fn sound_pool_counts(&self) -> Option<(usize, usize)> {
        self.sound.as_ref().map(SoundSystem::pool_counts)
    }

    /// The mixer's voice counters: started, 3-D pool steals, total-budget steals, refusals, 2-D
    /// drops, same-sound suppressions and plays beyond their own `FallOffMax` (`SOUND-01-30`/`-31`).
    pub fn sound_voice_stats(&self) -> Option<sf_sound::mixer::VoiceStats> {
        self.sound.as_ref().map(SoundSystem::voice_stats)
    }

    /// The stream chain's four factors and its smooth step (`SOUND-01-29`).
    pub fn sound_stream(&self) -> Option<sf_sound::mixer::StreamVolume> {
        self.sound.as_ref().map(SoundSystem::stream_volume)
    }

    /// The `SpeakerType` output layout in force, of the running sound system.
    pub fn sound_output_layout(&self) -> Option<sf_sound::SpeakerType> {
        self.sound.as_ref().map(SoundSystem::output_layout)
    }

    /// The `SndEnvSounds.lua` category of the map's terrain (the placement the world-ambience
    /// one-shots would use). OURS: the engine's emitter is a terrain tile and its zones are per
    /// region; this is the map's most common landscape category (SOUND-01-9).
    pub fn sound_ambience_category(&self) -> Option<&str> {
        self.game.as_deref().and_then(Game::map_ambience_category)
    }

    /// The number of `AttachSound` rows the map's ambience category has ready (0 without one):
    /// how many one-shots a map would have to draw from (SOUND-01-9).
    pub fn sound_ambience_rows(&self) -> u32 {
        self.game.as_deref().map_or(0, Game::map_ambience_rows)
    }

    /// The heaviest terrain categories by ground weight, `(category, weight)`, of the loaded map:
    /// the table the ambience category is picked from (SOUND-01-9), for the probe.
    pub fn sound_ambience_weights(&self) -> Vec<(String, u32)> {
        self.game
            .as_deref()
            .map(|g| g.map_ambience_weights().to_vec())
            .unwrap_or_default()
    }

    /// How many one-shot sources the map's ambience category schedules (the loops excluded).
    pub fn sound_ambience_sources(&self) -> usize {
        self.game.as_deref().map_or(0, Game::map_ambience_sources)
    }

    /// The map's ambience blocks: one per landscape sound block (SOUND-01-42).
    pub fn sound_ambience_nodes(&self) -> usize {
        self.game.as_deref().map_or(0, Game::map_ambience_nodes)
    }

    /// The category's own ground share over all its blocks, in percent (`0x00574DD0`'s
    /// `count * 100 / nodes`, the sum over the category's blocks, SOUND-01-26).
    pub fn sound_ambience_share(&self) -> f32 {
        self.game.as_deref().map_or(0.0, Game::map_ambience_share)
    }

    /// The ambience one-shots fired so far, `(world tick, cue)`, in time order (SOUND-01-9).
    pub fn sound_ambience_onsets(&self) -> Vec<(u64, String)> {
        self.game
            .as_deref()
            .map(|g| g.ambience_onsets().to_vec())
            .unwrap_or_default()
    }

    /// The effect cues started so far, `(world tick, cue)` (SOUND-01-16).
    pub fn sound_effect_onsets(&self) -> Vec<(u64, String)> {
        self.game
            .as_deref()
            .map(|g| g.effect_onsets().to_vec())
            .unwrap_or_default()
    }

    /// The mod voices' lines the world asked for, `(world tick, figure, cue)` (SOUND-01-MODS).
    pub fn sound_voice_lines(&self) -> Vec<(u64, u16, String)> {
        self.game
            .as_deref()
            .map(|g| g.voice_lines().to_vec())
            .unwrap_or_default()
    }

    /// The track the music director is playing now (if a device runs).
    pub fn music_track(&self) -> Option<u32> {
        self.sound.as_ref().and_then(SoundSystem::current_track)
    }

    /// The location region the avatar stands in, `(OpenerId, LoopId)`, if any
    /// (`SndSetAvatarPosition` + `SndGetLocationTrack`, SOUND-01-28).
    pub fn music_region(&self) -> Option<(u32, u32)> {
        self.sound.as_ref().and_then(SoundSystem::music_region)
    }

    /// The fight music the combat status asks for (SndSetCombatStatus), as a name.
    pub fn fight_music(&self) -> Option<&'static str> {
        self.game
            .as_deref()
            .and_then(Game::combat_music)
            .map(|m| m.name())
    }

    /// The track id the fight music asks for, from the shipped library.
    pub fn fight_music_track(&self) -> Option<u32> {
        self.game.as_ref().and(self.fight_music.track())
    }

    /// The sound failures reported so far, by name (a missing file is reported once).
    pub fn sound_notes(&self) -> Vec<String> {
        self.sound_notes.iter().cloned().collect()
    }

    /// How many footsteps played (they are counted, not logged).
    pub fn steps_played(&self) -> u32 {
        self.steps_played
    }

    /// How often each footstep cue was asked for (SOUND-01-47).
    pub fn step_cues(&self) -> &BTreeMap<String, u32> {
        &self.step_cues
    }

    fn note(&self, text: impl Into<String>) {
        let text = text.into();
        eprintln!("spellforce: {text}");
    }

    /// The campaign start's milestone line (campload-r46, `OPENFORCE_PROFILE`): the ms since the
    /// campaign button's click. Nothing prints while no campaign start runs.
    fn profile_campaign_start(&self, milestone: &str) {
        if let (true, Some(started)) = (crate::perf_probe::profiling(), self.campaign_started_at) {
            eprintln!(
                "profile: campaign start, {milestone} at {:.0} ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
        }
    }

    fn enter(&mut self, phase: Phase) {
        self.phase = phase;
        self.transitions.push(phase);
        eprintln!("spellforce: state -> {}", phase.name());
        if let Some(at) = self.click_probe.at {
            let ms = at.elapsed().as_secs_f64() * 1000.0;
            if self.click_probe.entered.is_none() {
                self.click_probe.entered = Some((phase.name().to_string(), ms));
            }
            if crate::perf_probe::profiling() {
                eprintln!(
                    "profile: phase entered {} {ms:.0} ms since the click",
                    phase.name()
                );
            }
        }
        if phase == Phase::InGame {
            self.release_menu_art();
            #[cfg(feature = "mem-count")]
            crate::mem_probe::mark("state InGame");
        }
        if phase == Phase::PreGame {
            // The campaign screen's saved-game list is inline: build it on every entry (a no-op
            // until the boot is done).
            if let Err(e) = self.ensure_pregame_list() {
                self.note(format!("pre-game list: {e}"));
            }
        }
    }

    // ----- Boot ------------------------------------------------------------------------------

    // ----- Video -----------------------------------------------------------------------------

    // ----- MainMenu --------------------------------------------------------------------------

    // ----- CharCreate ------------------------------------------------------------------------

    // ----- Loading ---------------------------------------------------------------------------

    // ----- Save and load ---------------------------------------------------------------------

    // ----- InGame ----------------------------------------------------------------------------

    /// One fixed tick without a window: the world steps, the scripts pump, the sound follows the
    /// camera. Returns false when there is no running game.
    pub fn tick(&mut self) -> bool {
        let Some(game) = self.game.as_deref_mut() else {
            return false;
        };
        let profile = crate::perf_probe::tick_profile_every();
        let mut at = Instant::now();
        game.step_once();
        if profile.is_some() {
            at = crate::perf_probe::tick_part("step_once", at);
        }
        game.refresh_view();
        if profile.is_some() {
            at = crate::perf_probe::tick_part("refresh_view", at);
        }
        // The sounds the tick started go into the game's own queue, where the mixer reads them.
        self.check_free_outcome();
        self.dialog_audio();
        self.fight_audio();
        if profile.is_some() {
            at = crate::perf_probe::tick_part("outcome_dialog_fight_audio", at);
        }
        self.update_sound(play::TICK);
        self.advance_offline_audio();
        if let Some(every) = profile {
            crate::perf_probe::tick_part("sound", at);
            crate::perf_probe::tick_done(every);
        }
        true
    }
}

impl sf_render::VeilSource for Shell {
    fn fog_veil(&mut self) -> sf_render::fogveil::VeilState {
        self.game
            .as_deref_mut()
            .map_or_else(Default::default, sf_render::VeilSource::fog_veil)
    }
}

impl LiveApp for Shell {
    fn event(&mut self, event: LiveEvent, viewport: (u32, u32)) {
        let started = Instant::now();
        let cpu_start = thread_cpu_time();
        let before = self.phase;
        if matches!(event, LiveEvent::Button { pressed: false, .. }) {
            self.click_probe = ClickProbe {
                at: Some(started),
                ..ClickProbe::default()
            };
        }
        self.handle_event(event, viewport);
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        if self.warm_step >= WARM_DONE {
            if self.recent_event_ms.len() >= 16 {
                self.recent_event_ms.pop_front();
            }
            self.recent_event_ms.push_back(ms);
        }
        // The menu screens' worst event and frame times (J6's check): only once the boot
        // warm-up is over, and only while a menu screen is up on both sides of the event (a
        // click that starts the credits movie is the movie's, not the menu's). The budget
        // counts thread CPU time: a loaded machine's scheduling pause is not our work.
        if self.warm_step >= WARM_DONE && menu_phase(before) && menu_phase(self.phase) {
            let work = work_elapsed_ms(started, cpu_start);
            self.menu_max_event_ms = self.menu_max_event_ms.max(work);
        }
        if crate::perf_probe::menu_timing() {
            eprintln!("menutime: event {event:?} in {before:?}: {ms:.2} ms");
        } else if crate::perf_probe::profiling() && ms >= 16.0 {
            eprintln!("profile: slow event {event:?} in {before:?}: {ms:.1} ms");
        }
    }

    fn frame(&mut self, viewport: (u32, u32)) -> LiveFrame {
        // The interface sheets nobody has read for a few seconds go back to their compressed
        // bands (UI-MEM-02); it looks at the clock and works about once a second.
        sf_ui::trim_bands();
        // A lost GPU device (ROBUST-01-04) leaves nothing to draw but everything to save: the game
        // writes its emergency save (ROBUST-01-06), the hook's wait takes the outcome into its
        // dialog and crash file, and the process ends with the error's own code so the harness
        // still reads 87 / 88 / 101.
        if let Some(code) = crate::crash::device_loss_waiting() {
            let _ = self.answer_device_loss();
            crate::crash::end_after_device_loss(code);
        }
        let started = Instant::now();
        let cpu_start = thread_cpu_time();
        // The warm-up frames themselves are excluded (the step advances inside `next_frame`).
        let warmed = self.warm_step >= WARM_DONE;
        self.replay_deferred();
        let mut frame = self.next_frame(viewport);
        self.add_menu_cursor(&mut frame);
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        let work = work_elapsed_ms(started, cpu_start);
        if let Some(at) = self.click_probe.at {
            // The frames of the second after a click: the worst, and the first one that shows the
            // phase the click led to.
            if at.elapsed().as_secs_f64() < 1.5 {
                self.click_probe.max_frame_ms = self.click_probe.max_frame_ms.max(ms);
            }
            if self.click_probe.entered.is_some() && self.click_probe.visible.is_none() {
                let shown = at.elapsed().as_secs_f64() * 1000.0;
                self.click_probe.visible = Some(shown);
                if crate::perf_probe::profiling() {
                    eprintln!(
                        "profile: first frame of {:?} drawn {shown:.0} ms since the click",
                        self.phase
                    );
                }
            }
        }
        if warmed && menu_phase(self.phase) {
            self.menu_max_frame_ms = self.menu_max_frame_ms.max(work);
        }
        if warmed {
            // The last 90 frames' times (the scenario's selection stall check).
            if self.recent_frame_ms.len() >= 90 {
                self.recent_frame_ms.pop_front();
            }
            self.recent_frame_ms.push_back(ms);
        }
        if crate::perf_probe::menu_timing() {
            eprintln!("menutime: frame in {:?}: {ms:.2} ms", self.phase);
        } else if crate::perf_probe::profiling() && ms >= 33.0 {
            eprintln!("profile: slow frame in {:?}: {ms:.1} ms", self.phase);
        }
        frame
    }

    /// Whether the game wants the window closed.
    fn wants_exit(&self) -> bool {
        self.exit || self.game.as_deref().is_some_and(Game::wants_exit)
    }

    fn thumbnail_wanted(&mut self) -> bool {
        self.thumb_wanted()
    }

    fn capture_request(&mut self) -> Option<PathBuf> {
        self.screenshot.clone()
    }

    fn capture_done(&mut self, path: &Path, result: Result<(u32, u32), String>) {
        if self.screenshot.as_deref() != Some(path) {
            return;
        }
        self.screenshot = None;
        match result {
            Ok(_) => self.note(format!("screenshot: {}", path.display())),
            Err(e) => self.note(format!("screenshot failed: {e}")),
        }
    }

    fn thumbnail_taken(&mut self, bgr: Vec<u8>) {
        self.thumb = Some(bgr);
        self.thumb_awaiting = 0;
    }

    fn effect_art(&mut self) -> Option<std::sync::Arc<sf_render::effects::EffectArt>> {
        self.game.as_deref().and_then(Game::effect_art)
    }

    fn take_scene(&mut self) -> Option<Scene> {
        // A whole new scene (a game started or left) first; else new figure nodes of the
        // running game.
        let pending = self.pending_scene.take();
        let scene = pending.or_else(|| self.game.as_deref_mut().and_then(Game::take_scene_growth));
        // A running game's own scene handed over while its first frame waits for it: this is the
        // upload whose report ends the wait (PERF-01-SCENE-47). The empty scene of a map change
        // (the game is dropped then) is never the one.
        if scene.is_some() && self.awaiting_scene && self.game.is_some() {
            self.scene_handed_for_wait = true;
        }
        scene
    }

    fn scene_extended(&mut self, extended: bool) {
        if let Some(game) = self.game.as_deref_mut() {
            LiveApp::scene_extended(game, extended);
        }
    }

    fn scene_rejected(&mut self) {
        if let Some(game) = self.game.as_deref_mut() {
            LiveApp::scene_rejected(game);
        }
    }

    fn scene_uploaded(&mut self, textures: usize) {
        if let Some(game) = self.game.as_deref_mut() {
            LiveApp::scene_uploaded(game, textures);
        }
        // The map's textures are on the GPU now: the loading screen gives way to the game
        // (PERF-01-SCENE-47 - it held it while the window uploaded the scene in slices). The
        // clock starts here, not at the install: the upload's wall time is not play time. Only
        // the scene the shell handed while it waited ends the wait: a report for the empty scene
        // of a map change, or for a hand-over still in flight for the map just left, must not.
        if self.awaiting_scene && self.scene_handed_for_wait {
            self.awaiting_scene = false;
            self.scene_handed_for_wait = false;
            if let Some(game) = self.game.as_deref_mut() {
                game.restart_clock();
            }
            self.enter(Phase::InGame);
        }
    }

    fn texture_art(&mut self) -> Option<sf_render::Art> {
        // The game's art holds the files a streaming load's textures are read from
        // (PERF-01-RAM); without this forward the window uploads nothing for them.
        self.game.as_deref_mut().and_then(LiveApp::texture_art)
    }

    fn late_mesh_updates(&mut self, drawn: &[bool]) -> Vec<sf_render::MeshUpdate> {
        self.game
            .as_deref_mut()
            .map(|game| LiveApp::late_mesh_updates(game, drawn))
            .unwrap_or_default()
    }
}

impl Shell {
    /// A scenario capture is pending: the frame settles the HUD's worker-built pictures after it
    /// chose its own step (r47; see `Game::request_capture_settle`).
    pub fn settle_capture(&mut self) {
        if let Some(game) = self.game.as_deref_mut() {
            game.request_capture_settle();
        }
    }

    fn handle_event(&mut self, event: LiveEvent, viewport: (u32, u32)) {
        if self.defer_for_thumb(event, viewport) {
            return;
        }
        // The engine stops its sound while the app is inactive and unpauses it on the way back
        // (ROBUST-01-05: `Eng_App_ProcessState` 0x00578370, case 3 runs `Eng_Sound_SetPaused(1)`
        // and the script's `SndStopMusic`, case 4 unpauses). Ours is the mixer's master gain: no
        // row sets it (the sliders are the buses), so 1 is its resting value; the voices and the
        // music keep their place and are silent in between - the sim stands still in `Game`.
        if let LiveEvent::Focus(focused) = event {
            self.window_focused = focused;
            if let Some(sound) = self.sound.as_mut() {
                sound.set_master_volume(if focused { 1.0 } else { 0.0 });
            }
            self.note(format!(
                "window: {}",
                if focused {
                    "active"
                } else {
                    "inactive - the game stands still and the sound is paused"
                }
            ));
        }
        if let LiveEvent::Key {
            key: LiveKey::Ctrl,
            pressed,
        } = event
        {
            self.ctrl_down = pressed;
        }
        // The LAN mod warning screen (owner 2026-12-20) is modal over the menu or the join screen.
        if self.lanmods.is_some() {
            match event {
                LiveEvent::Cursor { x, y } => {
                    self.cursor = (x, y);
                    self.lanmods_pointer(viewport, None);
                }
                LiveEvent::Button {
                    button: LiveButton::Left,
                    pressed,
                } => self.lanmods_pointer(viewport, Some(pressed)),
                LiveEvent::Key { key, pressed: true } => self.lanmods_key(key),
                _ => {}
            }
            return;
        }
        // The mod apply banner (MODREPO-01-122, -123) sits over the menu and the pre-game screens.
        if matches!(
            self.phase,
            Phase::MainMenu | Phase::FreeGame | Phase::PreGame
        ) && self.mods_banner().is_some()
        {
            if let LiveEvent::Button {
                button: LiveButton::Left,
                pressed: true,
            } = event
            {
                if self.mods_banner_press() {
                    return;
                }
            }
        }
        match self.phase {
            Phase::Video => {
                // OPENFORCE_INTRO_NOSKIP: a measuring run that must see the whole movie.
                if std::env::var_os("OPENFORCE_INTRO_NOSKIP").is_none()
                    && matches!(
                        event,
                        LiveEvent::Key { pressed: true, .. }
                            | LiveEvent::Button { pressed: true, .. }
                    )
                {
                    self.end_intro("skipped");
                }
            }
            Phase::MainMenu => match event {
                LiveEvent::Key {
                    key: LiveKey::Insert,
                    pressed: true,
                } if self.ctrl_down => {
                    // Quickstart (ours): the unattended start of the Order of the Dawn's first map.
                    self.note("menu: quickstart (Ctrl+Insert)");
                    self.quickstart = true;
                    self.options.autostart = true;
                }
                LiveEvent::Cursor { x, y } => {
                    self.cursor = (x, y);
                    self.menu_pointer(viewport, None);
                }
                LiveEvent::Button {
                    button: LiveButton::Left,
                    pressed,
                } => self.menu_pointer(viewport, Some(pressed)),
                LiveEvent::Key {
                    key: LiveKey::F10,
                    pressed: true,
                } => {
                    self.open_save_load(SaveLoadMode::Load);
                }
                _ => {}
            },
            Phase::Options => match event {
                LiveEvent::Cursor { x, y } => {
                    self.cursor = (x, y);
                    self.options_pointer(viewport, None);
                }
                LiveEvent::Button {
                    button: LiveButton::Left,
                    pressed,
                } => self.options_pointer(viewport, Some(pressed)),
                // The Mods tab's list scrolls (ours).
                LiveEvent::Wheel(notches) => {
                    let view = Viewport::new(viewport.0.max(1), viewport.1.max(1));
                    if let Some((x, y)) = view.to_canvas(self.cursor.0 as i32, self.cursor.1 as i32)
                    {
                        if let Some(ui) = self.options_ui.as_mut() {
                            let _ = ui.window.wheel(x, y, notches.round() as i32);
                        }
                    }
                }
                LiveEvent::Key {
                    key: LiveKey::Escape,
                    pressed: true,
                } => self.options_escape(),
                LiveEvent::Key { key, pressed } => {
                    // The Controls page captures the key for a rebind (INPUT-02-KEYS).
                    if let Some(ui) = self.options_ui.as_mut() {
                        let _ = ui.window.key_event(key, pressed);
                    }
                }
                _ => {}
            },
            Phase::PreGame => match event {
                LiveEvent::Cursor { x, y } => {
                    self.cursor = (x, y);
                    self.pregame_pointer(viewport, None);
                }
                LiveEvent::Button {
                    button: LiveButton::Left,
                    pressed,
                } => self.pregame_pointer(viewport, Some(pressed)),
                // The saved-games list scrolls (a hero with more saves than rows).
                LiveEvent::Wheel(notches) => {
                    if let Some(ui) = self.saveload.as_mut() {
                        ui.window.wheel(-(notches.round() as i32) * 3);
                    }
                    if let Some(ui) = self.pregame.as_mut() {
                        ui.screen.touch_list();
                    }
                }
                LiveEvent::Key {
                    key: LiveKey::Escape,
                    pressed: true,
                } => self.pregame_action(sf_ui::PregameAction::Back),
                // Up and Down walk the saved-games list (S-013).
                LiveEvent::Key {
                    key: key @ (LiveKey::Up | LiveKey::Down),
                    pressed: true,
                } => {
                    if let Some(ui) = self.saveload.as_mut() {
                        ui.window
                            .step_selection(if key == LiveKey::Up { -1 } else { 1 });
                    }
                    if let Some(ui) = self.pregame.as_mut() {
                        ui.screen.touch_list();
                    }
                }
                _ => {}
            },
            Phase::FreeGame => match event {
                LiveEvent::Cursor { x, y } => {
                    self.cursor = (x, y);
                    self.free_game_pointer(viewport, None);
                }
                LiveEvent::Button {
                    button: LiveButton::Left,
                    pressed,
                } => self.free_game_pointer(viewport, Some(pressed)),
                LiveEvent::Wheel(notches) => self.free_game_wheel(notches),
                LiveEvent::Key { key, pressed: true } => self.free_game_key(key),
                // The lobby's text fields (MP-01-19).
                LiveEvent::Text(c) => self.free_game_text(c),
                _ => {}
            },
            Phase::Mods => match event {
                LiveEvent::Cursor { x, y } => {
                    self.cursor = (x, y);
                    self.mods_pointer(viewport, None);
                }
                LiveEvent::Button {
                    button: LiveButton::Left,
                    pressed,
                } => self.mods_pointer(viewport, Some(pressed)),
                LiveEvent::Wheel(notches) => self.mods_wheel(notches),
                LiveEvent::Key { key, pressed: true } => self.mods_key(key),
                _ => {}
            },
            Phase::Statistics => match event {
                LiveEvent::Cursor { x, y } => {
                    self.cursor = (x, y);
                    self.statistics_pointer(viewport, None);
                }
                LiveEvent::Button {
                    button: LiveButton::Left,
                    pressed,
                } => self.statistics_pointer(viewport, Some(pressed)),
                LiveEvent::Key { key, pressed: true } => self.statistics_key(key),
                _ => {}
            },
            Phase::CharCreate => match event {
                LiveEvent::Cursor { x, y } => {
                    self.cursor = (x, y);
                    self.creator_pointer(viewport, None);
                }
                LiveEvent::Button {
                    button: LiveButton::Left,
                    pressed,
                } => self.creator_pointer(viewport, Some(pressed)),
                other => self.creator_event(other),
            },
            Phase::SaveLoad => match event {
                LiveEvent::Cursor { x, y } => {
                    self.cursor = (x, y);
                    self.saveload_pointer(viewport, None);
                }
                LiveEvent::Button {
                    button: LiveButton::Left,
                    pressed,
                } => self.saveload_pointer(viewport, Some(pressed)),
                LiveEvent::Wheel(notches) => {
                    if let Some(ui) = self.saveload.as_mut() {
                        // Positive is away from the user: the list scrolls up.
                        ui.window.wheel(-(notches.round() as i32) * 3);
                    }
                }
                LiveEvent::Key {
                    key: LiveKey::Escape,
                    pressed: true,
                } => {
                    if let Some(ui) = self.saveload.as_mut() {
                        if let Some(ev) = ui.window.escape() {
                            self.save_load_outcome(ev);
                        } else {
                            self.saveload = None;
                            if self.game.is_some() {
                                self.enter(Phase::InGame);
                            } else if let Err(e) = self.open_menu() {
                                self.note(format!("cannot reopen menu: {e}"));
                                self.exit = true;
                            }
                        }
                    }
                }
                LiveEvent::Key {
                    key: key @ (LiveKey::Up | LiveKey::Down),
                    pressed: true,
                } => {
                    if let Some(ui) = self.saveload.as_mut() {
                        ui.window
                            .step_selection(if key == LiveKey::Up { -1 } else { 1 });
                    }
                }
                LiveEvent::Text(c) => {
                    if let Some(ui) = self.saveload.as_mut() {
                        ui.window.text(c);
                    }
                }
                LiveEvent::Key {
                    key: LiveKey::Backspace,
                    pressed: true,
                } => {
                    if let Some(ui) = self.saveload.as_mut() {
                        ui.window.backspace();
                    }
                }
                LiveEvent::Key {
                    key: LiveKey::Enter,
                    pressed: true,
                } => {
                    if let Some(ui) = self.saveload.as_mut() {
                        // Enter on a row in Load mode loads it.
                        if ui.window.mode == SaveLoadMode::Load {
                            if let Some(i) = ui.window.selected() {
                                if ui
                                    .window
                                    .entries()
                                    .get(i)
                                    .map(|r| r.damaged.is_none())
                                    .unwrap_or(false)
                                {
                                    self.save_load_outcome(SaveLoadEvent::Load(i));
                                }
                            }
                        } else {
                            // Enter saves under the typed name.
                            let name = ui.window.name.clone();
                            if !name.trim().is_empty() {
                                self.save_load_outcome(SaveLoadEvent::Save(name));
                            }
                        }
                    }
                }
                _ => {}
            },
            Phase::InGame => {
                // Escape order: an armed spell is put away first, then a cutscene is skipped
                // (both the game's), and only then the menu.
                let game_takes_escape = self.game.as_deref().is_some_and(|g| g.escape_is_mine());
                if !game_takes_escape
                    && matches!(
                        event,
                        LiveEvent::Key {
                            key: LiveKey::Escape,
                            pressed: true
                        }
                    )
                {
                    // Escape opens the game menu (INPUT-01-14); its "Main Menu" leaves.
                    if let Some(game) = self.game.as_deref_mut() {
                        if !game.open_menu_now(viewport) {
                            self.note("Esc: no menu art, back to the main menu");
                            self.leave_running_game();
                        }
                    }
                    return;
                }
                if let Some(game) = self.game.as_deref_mut() {
                    game.event(event, viewport);
                    // The game's own Escape handling is the shell's job.
                    game.take_exit();
                }
                self.game_menu_events();
            }
            _ => {}
        }
    }

    /// A copy of `frame` for the save/load window's frozen background, built in the buffers of
    /// the previous copy (the transforms and the effect batch are the big parts); the old copy
    /// is consumed. Equal to `frame.clone()`.
    fn copy_for_keeping(&mut self, frame: &mut LiveFrame) -> LiveFrame {
        let (mut transforms, mut effects) = match self.last_game_frame.take() {
            Some(old) => (old.transforms, old.effects),
            None => (Vec::new(), None),
        };
        let big = (std::mem::take(&mut frame.transforms), frame.effects.take());
        let mut kept = frame.kept();
        frame.transforms = big.0;
        frame.effects = big.1;
        transforms.clone_from(&frame.transforms);
        match (&mut effects, &frame.effects) {
            (Some(d), Some(s)) => {
                d.vertices.clone_from(&s.vertices);
                d.runs.clone_from(&s.runs);
                d.lights.clone_from(&s.lights);
            }
            (d, s) => *d = s.clone(),
        }
        kept.transforms = transforms;
        kept.effects = effects;
        kept
    }

    fn next_frame(&mut self, viewport: (u32, u32)) -> LiveFrame {
        let now = Instant::now();
        let real = now.saturating_duration_since(self.last_frame);
        self.last_frame = now;
        self.last_viewport = viewport;
        // The updater's marker (the check's result) is looked for again twice a second.
        self.pending.poll();
        // The mod apply marker and the hot-add watcher (MODREPO-01-121, -122).
        self.poll_mods_runtime();
        // The screens the menu can open are built and rendered off the window thread (J6): take
        // what is finished, warm while the menu is up, and switch to a pending screen when its
        // build arrives.
        self.poll_warmer();
        if self.phase == Phase::MainMenu && self.async_load {
            // The warm-up is spread over the menu's first frames so the menu appears at once
            // (`J6`): the worker (its own thread) is started first, then the options dialog and
            // the hero preview (its own thread since perf3-r68) on the next frames. The player
            // has not clicked yet.
            // The menu's own first picture comes first (perf-r68, PERF-01-68): the worker's screen
            // builds sample their art on every core, and started in the same frame they doubled
            // the 4K picture's time. The worker starts on the frame after it.
            let menu_drawn = self.menu.as_ref().is_none_or(|m| m.kept.is_drawn());
            match self.warm_step {
                0 if !menu_drawn => {}
                0 => {
                    self.warm_screens(viewport);
                    self.warm_step = 1;
                }
                1 => {
                    // The campaign screen's heroes come from the save folders' rows (campload-r46):
                    // parsed on the warm worker while the menu is up, so the first Campaign click
                    // shows the hero at once instead of a second later. The worker takes the
                    // request after the campaign screens (the click needs those first).
                    self.request_save_rows();
                    self.warm_step = 2;
                }
                2 => {
                    self.warm_options(viewport);
                    self.warm_step = 3;
                }
                3 => self.warm_step = 4,
                4 => {
                    self.warm_preview(viewport);
                    self.warm_step = 5;
                }
                _ => {}
            }
        }
        self.resolve_pending_screens(viewport);
        if self.phase == Phase::Video {
            if let Some(intro) = self.intro.as_mut() {
                if intro.poll() == crate::intro::IntroStatus::Playing {
                    let image = intro.image(viewport);
                    // The music director keeps running: it is what fades the menu music out for
                    // the movie (the transition table's 5 s, UI-01-41).
                    self.update_sound(real.min(play::MAX_LAG));
                    if std::env::var_os("OPENFORCE_INTRO_NOSKIP").is_some() {
                        if let Some(sound) = self.sound.as_ref() {
                            let second = sound.music_clock_ms() / 1000;
                            if second != self.music_logged {
                                self.music_logged = second;
                                eprintln!(
                                    "spellforce: music at {second} s: track {:?}, {} voice(s)",
                                    sound.current_track(),
                                    sound.voice_count()
                                );
                            }
                        }
                    }
                    return LiveFrame::image(image);
                }
            }
            self.end_intro("ended");
        }
        // The unattended start walks the menu, the pre-game screen and the creation screen. Each
        // screen may arrive frames after its click (the warmer builds it, J6), so every step
        // waits for its own screen and the autostart ends only once the hero is accepted.
        if self.phase == Phase::MainMenu
            && self.pending_pregame.is_none()
            && (self.options.autostart || self.options.load.is_some())
        {
            self.menu_action(MenuAction::StartCampaign(sf_ui::Campaign::OrderOfDawn));
        }
        if self.options.autostart && self.phase == Phase::PreGame && self.pending_creator.is_none()
        {
            // The campaign opens the pre-game screen (UI-01-21): take its "New Character".
            self.pregame_action(sf_ui::PregameAction::NewCharacter);
        }
        // The LAN lobby's unattended path (MP-01-19): the walk to the free-game screen the
        // player makes (Free Game, a character when no save gives one, the lobby's own stage), then the lobby opens
        // over the screen and pumps beside it every frame.
        let mp = &self.options.mp;
        if mp.host || mp.join.is_some() || mp.controls {
            if self.phase == Phase::MainMenu && self.pending_creator.is_none() {
                self.menu_action(MenuAction::FreeGame);
            }
            if self.phase == Phase::CharCreate && self.pending_creator.is_none() {
                // The lobby's hero: the engine's start avatar, the same outcome the
                // unattended campaign start takes.
                self.creation_outcome(Some(
                    sf_ui::CharOutcome::Start(AvatarChoice::engine_start()),
                ));
            }
            if self.phase == Phase::FreeGame && self.lobby.is_none() && !self.options.mp.controls {
                if self.options.mp.host {
                    self.open_host_lobby();
                } else if let Some(target) = self.options.mp.join.clone() {
                    self.open_join_lobby(&target);
                }
            }
        }
        // A lobby opened from the screen's own controls pumps the same way (MP-01-19).
        if self.phase == Phase::FreeGame {
            self.poll_lan_refresh();
            self.lobby_pump();
        }
        if self.options.autostart {
            let prologue = self.options.tutorial;
            // Unattended: the T-001 hero (a black mage, Charisma and Wisdom raised to the
            // level-1 cap); Accept needs the whole stat pool spent, as in the engine.
            if self.phase == Phase::CharCreate {
                self.options.autostart = false;
                let quick = self.quickstart;
                let outcome = self.creator.as_mut().and_then(|ui| {
                    if quick {
                        // Quickstart (ours): a Black Mage of the Death specialisation (chunk 2039:
                        // ability 7 = Black Magic, specialisation 1 = Death), every point on
                        // Intelligence and Wisdom (15 each: the pool of 30 at the level-1 cap).
                        if !ui.screen.skip_prologue() {
                            let _ = ui.screen.act(sf_ui::CharAction::ToggleSkipPrologue);
                        }
                        let _ = ui.screen.act(sf_ui::CharAction::Archetype(
                            sf_game::avatar::Archetype::BlackMage,
                        ));
                        let _ = ui.screen.act(sf_ui::CharAction::Spec(1));
                        for stat in [
                            sf_game::avatar::Stat::Intelligence,
                            sf_game::avatar::Stat::Wisdom,
                        ] {
                            for _ in 0..15 {
                                let _ = ui.screen.act(sf_ui::CharAction::StatUp(stat));
                            }
                        }
                        return ui.screen.act(sf_ui::CharAction::Accept);
                    }
                    // The unattended run is the Greyfell run ("Skip Prologue" checked); a run
                    // that asked for the prologue leaves the box at its default (unchecked),
                    // which is what the creation screen starts with (UI-01-41).
                    if !prologue && !ui.screen.skip_prologue() {
                        let _ = ui.screen.act(sf_ui::CharAction::ToggleSkipPrologue);
                    }
                    let _ = ui.screen.act(sf_ui::CharAction::Archetype(
                        sf_game::avatar::Archetype::BlackMage,
                    ));
                    for stat in [
                        sf_game::avatar::Stat::Charisma,
                        sf_game::avatar::Stat::Wisdom,
                    ] {
                        for _ in 0..15 {
                            let _ = ui.screen.act(sf_ui::CharAction::StatUp(stat));
                        }
                    }
                    ui.screen.act(sf_ui::CharAction::Accept)
                });
                self.creation_outcome(outcome);
            }
        }
        if self.phase == Phase::SaveLoad {
            let image = match &self.frozen_frame {
                Some(f) => f.clone(),
                None => {
                    // no frozen frame: draw the window over black
                    let mut surface =
                        sf_render::hud::Surface::new(viewport.0.max(1), viewport.1.max(1)).ok();
                    if let Some(s) = surface.as_mut() {
                        s.fill([0, 0, 0, 255]);
                    }
                    sf_render::LiveFrame::image(surface.map(|s| s.into_frame()).unwrap_or_else(
                        || sf_render::gpu::Frame {
                            width: 1,
                            height: 1,
                            rgba8: vec![0, 0, 0, 255],
                        },
                    ))
                }
            };
            let mut live = image;
            let _ = self.fonts_for(viewport.1);
            if let (Some((_, fonts)), Some(ui)) = (self.ui_fonts.as_ref(), self.saveload.as_mut()) {
                // The kept layer: what changed since the last frame is repainted under a clip
                // (UI-TREE-16); a pointer move that changes no look repaints nothing.
                let view = sf_ui::Viewport::new(viewport.0.max(1), viewport.1.max(1));
                if let Ok(frame) = ui.picture.image(&ui.window, &ui.layout, fonts, view) {
                    // Handed over as it is: an unchanged popup copies and uploads nothing
                    // (UI-TREE-17; before, 33 MB a frame at 4K).
                    live.marks = Some(sf_render::MarksLayer::covering_shared(frame));
                }
            }
            self.update_sound(real.min(play::MAX_LAG));
            return live;
        }
        if self.phase == Phase::Loading {
            // The cloak's freeze (CAMPAIGN-01-20 review): the close-up is drawn live — the
            // world stands still, but the portal's own effect keeps playing under the veil on
            // the freeze's presentation clock — while the map builds, the destination's name
            // and the thin bar over it. A freeze whose game is gone falls back to the still
            // frame it captured, then to the plain loading screen below.
            if matches!(self.cloak, Some(CloakLeg::Freeze)) {
                if let Some(state) = self.travel_bar.as_mut() {
                    state.frames = state.frames.saturating_add(1);
                }
                // The freeze's clock rides what the flight's did: a fixed tick per presented
                // frame in a scenario run, the frame's real time in a live preview.
                let dt = if sf_render::frame_tick_budget() > 0 {
                    play::TICK.as_secs_f32()
                } else {
                    real.min(play::MAX_LAG).as_secs_f32()
                };
                let drawn = self
                    .game
                    .as_deref_mut()
                    .map(|game| game.freeze_frame(viewport, dt))
                    .or_else(|| self.frozen_frame.clone());
                let mut marked = None;
                if let Some(mut frame) = drawn {
                    let _ = self.fonts_for(viewport.1);
                    if let (Some((_, fonts)), Some(state)) =
                        (self.ui_fonts.as_ref(), self.travel_bar.as_ref())
                    {
                        frame.marks = cloak_freeze_layer(fonts, viewport, state);
                        marked = Some(frame);
                    }
                }
                if let Some(frame) = marked {
                    // The build's tail runs under the veil, exactly as the plain load does —
                    // but the freeze holds a breath past the pan even when the overlapped build
                    // finished long ago: the fade through black reads as one held note, and the
                    // freeze's own captures land inside it.
                    if self
                        .travel_bar
                        .as_ref()
                        .is_some_and(|state| state.frames >= travel::FREEZE_BEAT_FRAMES)
                    {
                        self.loading_step();
                    } else {
                        self.loading_shown = true;
                    }
                    self.presented_game_frame = true;
                    return frame;
                }
            }
            // The pull back out (CAMPAIGN-01-20): the new map is already the running game and
            // its arrival flight plays while the scene uploads in the window's slices — the
            // plain loading screen must not flash between the freeze and the game (round 63,
            // the owner's finding: it stood there for about a second). The veil unloads on the
            // flight's own clock, continuous with the freeze's deep alpha; `scene_uploaded`
            // enters the game and `cloak_ingame` carries the veil the rest of the way.
            if matches!(self.cloak, Some(CloakLeg::Morph)) {
                // A frame without the game's clock (the game dropped under the shell's leg)
                // holds the freeze's deep alpha: the clock default 0 keeps the veil full, the
                // flight's end time would jump the veil to nothing in one frame - a pop.
                let secs = self
                    .game
                    .as_deref()
                    .and_then(Game::cloak_clock)
                    .unwrap_or(0.0);
                let veil = f64::from(VEIL_DEEP)
                    * ((travel::MORPH_VEIL_SECONDS - secs) / travel::MORPH_VEIL_SECONDS)
                        .clamp(0.0, 1.0);
                let dt = if sf_render::frame_tick_budget() > 0 {
                    play::TICK.as_secs_f32()
                } else {
                    real.min(play::MAX_LAG).as_secs_f32()
                };
                if let Some(mut frame) = self
                    .game
                    .as_deref_mut()
                    .map(|game| game.freeze_frame(viewport, dt))
                {
                    frame.marks = veil_layer(viewport, veil.round() as u8);
                    self.loading_step();
                    self.presented_game_frame = true;
                    return frame;
                }
            }
            // The loading screen is the original's own picture for a new game and for a map
            // change alike; on a change the destination's name and a thin bar sit at the bottom
            // of the picture (the owner: keep the screen, move the text - no centred box).
            self.presented_game_frame = false;
            if self.cloak.is_some() {
                self.cloak_flash_frames = self.cloak_flash_frames.saturating_add(1);
            }
            if let Some(state) = self.travel_bar.as_mut() {
                state.frames = state.frames.saturating_add(1);
            }
            let image = self.screen_image(viewport);
            self.loading_step();
            if let Ok(image) = image {
                let mut live = LiveFrame::image(image);
                live.image_patch = self.image_patch.take();
                let _ = self.fonts_for(viewport.1);
                if let (Some((_, fonts)), Some(state)) =
                    (self.ui_fonts.as_ref(), self.travel_bar.as_ref())
                {
                    live.marks = Some(travel_bar_layer(fonts, viewport, state));
                }
                return live;
            }
        }
        if self.phase == Phase::InGame {
            // The campaign start's end (campload-r46): the first frame the avatar is drawn in.
            if let Some(started) = self.campaign_started_at.take() {
                if crate::perf_probe::profiling() {
                    eprintln!(
                        "profile: campaign start, first frame with the avatar at {:.0} ms",
                        started.elapsed().as_secs_f64() * 1000.0
                    );
                }
            }
            // The session's requests first (MP-01-21): a checkpoint to save for a returning
            // player, or the world every peer holds to load (the phase then is Loading).
            self.mp_events();
            self.spawn_rejoiner();
            if self.phase != Phase::InGame {
                return self.next_frame(viewport);
            }
            // The free game's outcome is read from the world before the frame runs it.
            let ingame_at = Instant::now();
            self.check_free_outcome();
            let ingame_outcome = ingame_at.elapsed().as_secs_f64() * 1000.0;
            let frame_no = self.frame_no.wrapping_add(1);
            self.frame_no = frame_no;
            if let Some(game) = self.game.as_deref_mut() {
                game.set_frame_no(frame_no);
                let frame = game.frame(viewport);
                let ingame_game = ingame_at.elapsed().as_secs_f64() * 1000.0;
                game.take_exit();
                // A portal arrival this frame asks for the next map (CAMPAIGN-01-05): a cloak
                // pans the camera in to the portal first (CAMPAIGN-01-20 draft); a bind point on
                // another map (CAMPAIGN-01-14) does the same change with its own platform and
                // cell, without the cloak.
                let change = game.take_map_change();
                let bind = game.take_bind_travel();
                let dev = game.take_dev_travel();
                // A final cutscene's EndGame (command 0x1FC0, PLAY-01-12): the extro plays and
                // the session returns to the menu.
                if game.take_end_game() {
                    self.begin_extro();
                }
                // The cloak takes a portal arrival into its pan (the flight needs the portal's
                // own data; the plain travel is the fallback when it cannot start).
                let cloaking = change
                    .as_ref()
                    .map(|change| self.cloak_begin(*change))
                    .unwrap_or(false);
                self.game_menu_events();
                let ingame_events = ingame_at.elapsed().as_secs_f64() * 1000.0;
                self.dialog_audio();
                self.fight_audio();
                let ingame_audio = ingame_at.elapsed().as_secs_f64() * 1000.0;
                self.update_sound(real.min(play::MAX_LAG));
                if crate::perf_probe::profiling() && ingame_at.elapsed().as_secs_f64() > 0.05 {
                    eprintln!(
                        "profile: in-game frame parts: outcome {ingame_outcome:.1}, game {:.1}, events {:.1}, dialog+fight audio {:.1}, update_sound {:.1} ms",
                        ingame_game - ingame_outcome,
                        ingame_events - ingame_game,
                        ingame_audio - ingame_events,
                        ingame_at.elapsed().as_secs_f64() * 1000.0 - ingame_audio
                    );
                }
                if (change.is_some() && !cloaking) || bind.is_some() || dev.is_some() {
                    // The window keeps the last steady frame of this map under the thin bar.
                    let mut frozen = frame.kept();
                    if let Some(camera) = self.last_camera {
                        frozen.camera = camera;
                    }
                    self.frozen_frame = Some(frozen);
                }
                if let Some(change) = change {
                    // Under the cloak the change waits in the pan until its veil is up, but a
                    // cloak that could not start travels at once.
                    if !cloaking {
                        if let Err(e) = self.begin_travel(change) {
                            self.note(format!("the map change failed: {e}"));
                        }
                    }
                } else if let Some(point) = bind {
                    if let Err(e) =
                        self.begin_travel_to(point.platform, point.cell(), "bind point".to_string())
                    {
                        self.note(format!("the bind point's map change failed: {e}"));
                    }
                } else if let Some(platform) = dev {
                    // The dev menu's travel: the platform's map, the avatar on its first start
                    // point (J2 item 6).
                    if let Err(e) = self.begin_travel_to_start(platform, "dev menu".to_string()) {
                        self.note(format!("the dev menu's map change failed: {e}"));
                    }
                }
                let frame = self.cloak_ingame(frame, viewport);
                // Kept for a save/load window's frozen background, without the HUD: a second
                // holder of the HUD picture would make the HUD's next repaint copy the whole
                // window-sized picture (`Arc::make_mut`) every frame (perf2-r39). The window
                // takes a copy of the HUD when it opens (`saving.rs`).
                // The copy reuses last frame's big buffers (the transforms, the effect batch):
                // a fresh half-megabyte allocation per frame cost its page faults (appcpu-r61).
                let mut frame = frame;
                let mut kept = self.copy_for_keeping(&mut frame);
                kept.hud = None;
                self.last_game_frame = Some(kept);
                self.last_camera = Some(frame.camera);
                // The menu's Save Game / Load Game: one frame after the request the game frame
                // drawn above no longer carries the menu, so that frame is what the window
                // freezes (opening it earlier would freeze the menu into the background).
                if let Some(mode) = self.saveload_request {
                    if self.saveload_armed {
                        self.saveload_request = None;
                        self.saveload_armed = false;
                        self.open_save_load(mode);
                    } else {
                        self.saveload_armed = true;
                    }
                }
                return frame;
            }
        }
        self.update_sound(real.min(play::MAX_LAG));
        match self.screen_image(viewport) {
            Ok(image) => {
                let mut live = LiveFrame::image(image);
                live.image_patch = self.image_patch.take();
                // The pending-update banner over the main menu and the free-game panel: one
                // line, Later and Details, never a modal (owner 2026-11-28). The picture is
                // built once per window size and line and handed over shared (uploaded once).
                // The save-failed message of a session's end sits over the menu in its place
                // until the player clicks (PLAY-01-12).
                if matches!(
                    self.phase,
                    Phase::MainMenu | Phase::FreeGame | Phase::PreGame
                ) {
                    let notice = if self.phase == Phase::MainMenu {
                        self.menu_notice.clone()
                    } else {
                        None
                    };
                    if let Some(text) = notice {
                        let fresh = self
                            .menu_notice_cache
                            .as_ref()
                            .is_some_and(|(w, h, t, _)| (*w, *h) == viewport && *t == text);
                        if !fresh {
                            if let Some((_, fonts)) = self.ui_fonts.as_ref() {
                                self.menu_notice_cache = menu::notice_frame(fonts, viewport, &text)
                                    .map(|frame| (viewport.0, viewport.1, text.clone(), frame));
                            }
                        }
                        if let Some((_, _, _, frame)) = self.menu_notice_cache.as_ref() {
                            live.marks = Some(sf_render::MarksLayer::covering_shared(
                                std::sync::Arc::clone(frame),
                            ));
                        }
                    } else if let Some(text) = self.mods_banner() {
                        let hot_only = self.mods_apply.is_hot_notice();
                        let fresh =
                            self.mods_banner_cache
                                .as_ref()
                                .is_some_and(|(w, h, t, hot, _)| {
                                    (*w, *h) == viewport && *t == text && *hot == hot_only
                                });
                        if !fresh {
                            if let Some((_, fonts)) = self.ui_fonts.as_ref() {
                                self.mods_banner_cache = menu::mods_banner_frame(
                                    fonts, viewport, &text, hot_only,
                                )
                                .map(|frame| {
                                    (viewport.0, viewport.1, text.clone(), hot_only, frame)
                                });
                            }
                        }
                        if let Some((_, _, _, _, frame)) = self.mods_banner_cache.as_ref() {
                            live.marks = Some(sf_render::MarksLayer::covering_shared(
                                std::sync::Arc::clone(frame),
                            ));
                        }
                    } else if let Some(text) = self.pending.banner() {
                        let fresh = self
                            .banner_cache
                            .as_ref()
                            .is_some_and(|(w, h, t, _)| (*w, *h) == viewport && *t == text);
                        if !fresh {
                            if let Some((_, fonts)) = self.ui_fonts.as_ref() {
                                self.banner_cache = menu::banner_frame(fonts, viewport, &text)
                                    .map(|frame| (viewport.0, viewport.1, text.clone(), frame));
                            }
                        }
                        if let Some((_, _, _, frame)) = self.banner_cache.as_ref() {
                            live.marks = Some(sf_render::MarksLayer::covering_shared(
                                std::sync::Arc::clone(frame),
                            ));
                        }
                    }
                } else {
                    // Off the menu the kept pictures (up to 33 MB at 4K) are not needed; a return
                    // to the menu builds them once more.
                    self.banner_cache = None;
                    self.mods_banner_cache = None;
                    self.menu_notice_cache = None;
                }
                live
            }
            Err(e) => {
                self.note(format!("cannot draw the screen: {e}"));
                self.exit = true;
                LiveFrame::image(sf_render::gpu::Frame {
                    width: 1,
                    height: 1,
                    rgba8: vec![0, 0, 0, 255],
                })
            }
        }
    }
}

/// Read access for the scenario harness (`scenario/`): what it needs to aim and to check.
impl Shell {
    pub(crate) fn running_game_mut(&mut self) -> Option<&mut Game> {
        self.game.as_deref_mut()
    }
    pub(crate) fn menu_tree(&self) -> Option<&sf_ui::tree::Tree<MenuAction>> {
        self.menu.as_ref().map(|m| m.kept.tree())
    }
    /// The campaign's pre-game screen, while it is up (UI-01-21), for the scenario harness.
    pub(crate) fn pregame_tree(&self) -> Option<&sf_ui::tree::Tree<sf_ui::PregameAction>> {
        self.pregame.as_ref().map(|p| p.screen.tree())
    }
    /// The worst event and frame time seen while a menu screen was up, ms (J6's check).
    /// The longest of the last 90 frames, ms (the frame-time budget check of a selection).
    pub fn recent_frame_max_ms(&self) -> f64 {
        self.recent_frame_ms.iter().copied().fold(0.0, f64::max)
    }

    /// The longest of the last 16 input events, ms (a click's handler: the selection stall).
    pub fn recent_event_max_ms(&self) -> f64 {
        self.recent_event_ms.iter().copied().fold(0.0, f64::max)
    }

    /// What followed the latest mouse release (the scenario probe `menu.click_*`).
    pub fn click_probe(&self) -> &ClickProbe {
        &self.click_probe
    }

    pub fn menu_click_max(&self) -> (f64, f64) {
        (self.menu_max_event_ms, self.menu_max_frame_ms)
    }

    /// How often a menu screen was built on the window thread (J6's structural check).
    pub fn menu_window_builds(&self) -> u32 {
        self.menu_window_builds
    }

    /// Whether the boot warm-up of the menu screens has finished (J6): before it, a click builds
    /// its screen on the window thread and the timings are not counted. The boot frames
    /// (`WARM_DONE`) are only when the workers were asked; a click series must also find every
    /// installed campaign slot's screen, the pre-game list, the options dialog, the custom list
    /// and the hero preview finished (menu_click_latency and addon_extro3 wait for this instead
    /// of a fixed time).
    pub fn menu_warm_done(&self) -> bool {
        let all_slots = self.warm_screens.contains_key(&Some(0))
            && self.boot.as_ref().is_none_or(|b| {
                (!(b.addons.addon1 || b.addons.addon2) || self.warm_screens.contains_key(&Some(1)))
                    && (!b.addons.addon2 || self.warm_screens.contains_key(&Some(2)))
            });
        self.warm_step >= WARM_DONE
            && all_slots
            && self.preview_job.is_none()
            && (self.preview_cache.is_some() || self.preview_failed)
            && self
                .warm_creators
                .contains_key(&(sf_ui::Campaign::OrderOfDawn, true))
            && self.warm_pregame_list.is_some()
            && self.options_ui.is_some()
            && self.warm_custom.is_some()
    }

    /// Note a menu screen built on the window thread (J6's check; the warmer and the deferred
    /// switch should make this 0 for a menu click series).
    pub(super) fn note_window_build(&mut self) {
        self.menu_window_builds = self.menu_window_builds.saturating_add(1);
    }

    /// The maps whose platform dumps the campaign keeps (CAMPAIGN-01-08/-09), for the probes.
    pub(crate) fn dump_stems(&self) -> Vec<String> {
        self.dumps.keys().cloned().collect()
    }
    /// The options dialog that is up: the main menu's or the game's.
    pub(crate) fn options_window(&self) -> Option<&sf_ui::OptionsWindow> {
        match self.phase {
            Phase::Options => self.options_ui.as_ref().map(|o| &o.window),
            Phase::InGame => self.game.as_deref()?.ui()?.menu_window(),
            _ => None,
        }
    }
    pub(crate) fn creator_screen(&self) -> Option<&CharCreate> {
        self.creator.as_ref().map(|c| &c.screen)
    }
    /// The cloak's leg, as the probe reads it (`""` when the cloak is not running).
    pub(crate) fn cloak_probe(&self) -> &'static str {
        match self.cloak {
            None => "",
            Some(CloakLeg::Pan) => "pan",
            Some(CloakLeg::Freeze) => "freeze",
            Some(CloakLeg::Morph) => "morph",
        }
    }
    /// Whether the frame the shell presented last came from the running game (the freeze's
    /// close-up or the morph's pull back out), not the plain loading screen (the probe of the
    /// no-flash rule, CAMPAIGN-01-20).
    pub(crate) fn cloak_flash_frames(&self) -> u32 {
        self.cloak_flash_frames
    }

    pub(crate) fn presented_game_frame(&self) -> bool {
        self.presented_game_frame
    }
    /// The last build's load phases in ms (the review's CAMPAIGN-01-20 phase table).
    pub(crate) fn load_phases(&self) -> Vec<(String, f64)> {
        self.last_load_phases.clone()
    }
    /// The last cloaked map change's wall cost in ms: the pan's and the whole presented
    /// transition's (pan + freeze; the load's own rows are [`Shell::load_phases`]).
    pub(crate) fn cloak_cost(&self) -> (f64, f64) {
        (self.last_cloak_pan_ms, self.last_cloak_total_ms)
    }
}

// ----- entry points --------------------------------------------------------------------------

/// ROBUST-01-05 on the event path: a window that loses focus stands the sim still (the engine
/// runs no frame at all while the app is inactive) and silences the mixer; regaining focus resumes
/// both, and the time spent away is not replayed. The events go in through `LiveEvent::Focus`, as
/// winit's `WindowEvent::Focused` sends them - no desktop input.
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod focus_tests {
    use super::*;

    fn install() -> Option<PathBuf> {
        std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.join("pak").is_dir())
    }

    /// One frame's worth of real time with no frame in between: the loop is unfocused and the
    /// compositor asked for nothing.
    const AWAY: Duration = Duration::from_millis(400);

    fn tick_of(shell: &Shell) -> u64 {
        shell.game.as_ref().unwrap().tick()
    }

    /// One frame that took [`AWAY`] of real time. The time is the test clock's, not slept: the
    /// binary's tests take no wall time into their frames (`play::set_frame_time`, flake48).
    fn one_frame(shell: &mut Shell) -> (u32, u32) {
        let viewport = (1280, 720);
        let before = crate::play::set_frame_time(Some(AWAY));
        shell.game.as_mut().unwrap().frame(viewport);
        crate::play::set_frame_time(before);
        viewport
    }

    #[test]
    fn a_window_that_loses_focus_stands_still_and_is_silent() {
        let Some(install) = install() else {
            return;
        };
        let mut shell = crate::shell::tests::running_shell(&install, None);
        // The mixer's master gain is what the Focus arm moves (the sliders are the buses); a
        // corpus that cannot start a sound system leaves the mute half untested.
        shell.sound = shell.start_sound();
        let viewport = (1280, 720);
        LiveApp::event(&mut shell, LiveEvent::Focus(true), viewport);
        if let Some(sound) = shell.sound.as_ref() {
            assert_eq!(sound.master_volume(), 1.0, "an active window is not muted");
        }

        // Active: 400 ms of real time runs the sim (the tick is 100 ms, one frame adds at most
        // 250 ms of it).
        let before = tick_of(&shell);
        one_frame(&mut shell);
        assert!(
            tick_of(&shell) > before,
            "an active window runs the sim: {} -> {}",
            before,
            tick_of(&shell)
        );

        // Focus lost: no tick at all, the same still picture, and the mixer at 0.
        LiveApp::event(&mut shell, LiveEvent::Focus(false), viewport);
        if let Some(sound) = shell.sound.as_ref() {
            assert_eq!(sound.master_volume(), 0.0, "an inactive window is silent");
        }
        let held = tick_of(&shell);
        one_frame(&mut shell);
        assert_eq!(
            tick_of(&shell),
            held,
            "the engine runs no frame while the app is inactive"
        );

        // Focus back: the sim runs again, and the time away was not replayed.
        LiveApp::event(&mut shell, LiveEvent::Focus(true), viewport);
        if let Some(sound) = shell.sound.as_ref() {
            assert_eq!(sound.master_volume(), 1.0, "the sound comes back");
        }
        let back = tick_of(&shell);
        one_frame(&mut shell);
        let after = tick_of(&shell);
        assert!(after > back, "the sim runs again: {back} -> {after}");
        assert!(
            after - back <= 3,
            "the time away is not replayed: {back} -> {after} ticks"
        );
    }
}
