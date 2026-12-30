// SPDX-License-Identifier: GPL-3.0-or-later
//! Music and stream handling (WP-12 T12.3): the track list, its transitions, and the selection
//! rule — all read out of the shipped scripts.
//!
//! The engine's streaming music is **entirely data-driven from Lua**, and the data is shipped:
//!
//! | what | where | what this module does with it |
//! |---|---|---|
//! | the track types and their priorities / interrupt sets | `script\SndTracks.lua:25-36` (`SndAddTrackType`) | [`StreamLibrary::track_type`], [`StreamLibrary::interrupts`] |
//! | the tracks | `script\SndTracks.lua:39-289` (`SndAddTrack`) | [`StreamLibrary::track`] |
//! | the per-map opener/plain pair | `script\SndTracks.lua:299+` (`SndDefineMapPlain`) | [`StreamLibrary::plain_for`] |
//! | the per-map regions | `script\SndTracks.lua:317+` (`SndDefineLocationTrack`) | [`StreamLibrary::regions_for`] |
//! | the transitions, with their fades and skips | `script\SndTrackTransitions.lua` (`SndAddTransition`) | [`TransitionTable::find`] |
//! | **which** track plays next | `script\SndSystemInit.lua:219-338` (`SndBuildTrackList`) | [`StreamLibrary::select`] |
//! | how a transition is applied | `script\SndTransitionEngine.lua:124-244` (`SndStreamPlayTransition`) | [`Transition::plan`] |
//!
//! # A track does not loop; a **self-transition** loops it
//!
//! There is no loop flag anywhere in the track data — `SndAddTrack{Id, File, Type, Volume}` has
//! four fields and none of them is one. A track repeats because the transition table carries an
//! entry whose `From` **and** `To` are its own file name, and the engine schedules that entry
//! [`TRANSITION_LEAD_MS`] before the track's end:
//!
//! ```lua
//! SndAddTransition{                                   -- SndTrackTransitions.lua:81-91
//!     From = "arena.mp3", To = "arena.mp3",
//!     Effects = {
//!         { Type = "FadeFrom", Start = ms(0,54,800), Stop = ms(0,55,500), Volume = 0 },
//!         { Type = "SetVolumeTo", Volume = 0 },
//!         { Type = "StartTo", Start = ms(0,54,800), Skip = {ms(0,0,460)}},
//!         { Type = "FadeTo", Start = ms(0,0,460), Stop = ms(0,0,560), Volume = 1 },
//!     }
//! }
//! ```
//!
//! So "loops" is a property of the **(track, transition table)** pair, and
//! [`StreamLibrary::is_loop`] answers it by asking the table. `SndTrackTransitions.lua` carries
//! 26 such self-entries (plus the `bone_temple_whisper → bone_temple` pair that chains two
//! files); a track with no self-entry plays once and the next candidate takes over.
//!
//! # Volume and fades are data
//!
//! * the **base volume** is the track's own `Volume` (`SndAddTrack{… Volume = 0.9}`), applied
//!   with `Stream:SetBaseVolume` (`SndTransitionEngine.lua:138`);
//! * the **fades** are the transition's `FadeFrom` / `FadeTo` / `SetVolumeTo` effects, each with
//!   `Start`, `Stop` and a target `Volume` in milliseconds (`SndTrackTransitions.lua:40-58`);
//! * a `StartTo` effect may **skip into** the next track — an exact time, a random one, or one of
//!   a list of times/ranges (`SndTrackTransitions.lua:20-38`).
//!
//! # The selection rule (verbatim shape, `SndSystemInit.lua:219-338`)
//!
//! 1. gather candidates: the main-menu track (when no game is running), the movie track (a Bink
//!    is playing), the night track (platform time `< 0.16` or `> 0.82`), the map's `PlainId` (or
//!    track 33 `plain_silence`), the combat track, the map's `OpenerId` (on a platform-entered
//!    event), the death track, and the region track the avatar stands in;
//! 2. drop any candidate whose type has a `MindTheGap` that has not elapsed — **the shipped data
//!    sets no `MindTheGap`, so on this data the filter is a no-op**;
//! 3. sort by the type's `Priority`, highest first;
//! 4. if the winner differs from the current track and the winner's type `Interrupts` the
//!    current type, interrupt now; else wait until `StreamNextTransition`.
//!
//! # What is OURS
//!
//! The engine picks among the tracks of one type with `random()` (`SndFindTrackByType`,
//! `SndSystemInit.lua:169`) and among equal-priority candidates with Lua's `sort` — which is not
//! stable, and the script itself leaves the case as a `TODO` (`:314`). This module does **no**
//! randomness: every choice is the caller's through [`Pick`], and the deterministic default
//! ([`FirstPick`]) takes the first candidate. The *rule* is the script's; the *tie-break* is
//! stated here and is OURS.
//!
//! The declarative parser below reads only the shape the two shipped files use — calls of the
//! form `Name{ field = value, … }` where a value is a number, a string, a table, a positional
//! call (`ms(a,b,c)`) or a bare identifier, with `if`/`elseif`/`else` chosen by
//! [`ScriptFlags`]. It is not a Lua interpreter and does not pretend to be one.

use std::collections::{BTreeMap, BTreeSet};

use sf_core::error::{Error, ErrorKind, R};

/// The engine schedules the next transition this far before a track's end
/// (`SndTransitionEngine.lua:236`, `SndSystemInit.lua:294`, `:327`).
pub const TRANSITION_LEAD_MS: i64 = 15_000;
/// The gap `SndStreamTransition` inserts when no transition entry matches
/// (`SndSystemInit.lua:310`).
pub const DEFAULT_GAP_MS: i64 = 2_000;
/// The lock after a *transition* (`SndTransitionEngine.lua:241`).
pub const LOCK_AFTER_TRANSITION_MS: i64 = 10_000;
/// The lock after a *plain start* (`SndSystemInit.lua:299`, `:324`).
pub const LOCK_AFTER_START_MS: i64 = 1_000;
/// The silence track the engine falls back to when a map defines no plain (`SndSystemInit.lua:245`).
pub const PLAIN_SILENCE_TRACK: u32 = 33;

/// Bounds on everything read from a script (`AGENTS.md`, rule "No panics on input").
pub const MAX_TRACKS: usize = 4096;
pub const MAX_TRACK_TYPES: usize = 256;
pub const MAX_TRANSITIONS: usize = 8192;
pub const MAX_EFFECTS_PER_TRANSITION: usize = 64;
pub const MAX_SKIP_ENTRIES: usize = 64;
pub const MAX_INTERRUPTS_PER_TYPE: usize = 64;
pub const MAX_SCRIPT_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_PARSE_STEPS: usize = 2_000_000;
pub const MAX_NESTING: usize = 16;

/// `SndSystemInit.lua:8-10`: `ms = function(min, sec, milli) return ((min*60)+sec)*1000+milli end`.
pub fn ms(min: i64, sec: i64, milli: i64) -> i64 {
    min.saturating_mul(60_000)
        .saturating_add(sec.saturating_mul(1_000))
        .saturating_add(milli)
}

/// The globals the shipped scripts branch on. `SndTracks.lua:42-48` and `:59-65` choose the
/// main-menu and battle tracks by add-on installation; Platinum v1.66 ships both add-ons, so
/// [`ScriptFlags::platinum`] is the shipped answer and [`ScriptFlags::none`] is the base game's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScriptFlags {
    pub addon_installed: bool,
    pub addon2_installed: bool,
}

impl ScriptFlags {
    /// The base game, no add-ons.
    pub const fn none() -> Self {
        Self {
            addon_installed: false,
            addon2_installed: false,
        }
    }

    /// Platinum Edition: `SpellForce` + both add-ons (the version this project targets).
    pub const fn platinum() -> Self {
        Self {
            addon_installed: true,
            addon2_installed: true,
        }
    }

    /// The value of a shipped boolean global, or `None` when it is not one this models.
    pub fn get(&self, name: &str) -> Option<bool> {
        match name {
            "SndAddonInstalled" => Some(self.addon_installed),
            "SndAddon2Installed" => Some(self.addon2_installed),
            _ => None,
        }
    }
}

/// A track type: its priority and the set of types it is allowed to interrupt
/// (`SndAddTrackType`, `SndTracks.lua:25-36`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackType {
    /// The type name (`"Battle"`, `"LocationLoop"`, …).
    pub name: String,
    /// Higher plays first (`SndBuildTrackList` sorts descending).
    pub priority: i32,
    /// The types this one may interrupt (`SndAddTrackType{Interrupts = {…}}`).
    pub interrupts: BTreeSet<String>,
    /// `MindTheGap`: a minimum time between two starts of this type. **The shipped data never
    /// sets it**; modelled because the rule reads it (`SndSystemInit.lua:301-302`).
    pub mind_the_gap_ms: Option<i64>,
}

/// One streaming track (`SndAddTrack{Id, File, Type, Volume}`).
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    /// The `Id` the rest of the data refers to.
    pub id: u32,
    /// The file name as stored, e.g. `"spellforce.mp3"` — the path is `sound\<File>`
    /// (`SndTransitionEngine.lua:132`, `:290`, `:320`).
    pub file: String,
    /// The track type name.
    pub track_type: String,
    /// The track's own base volume (`Stream:SetBaseVolume(StreamTracks[next].Volume)`).
    pub volume: f32,
}

impl Track {
    /// The virtual path the engine builds for this track: `sound\<File>`
    /// (`SndTransitionEngine.lua:132`).
    pub fn virtual_path(&self) -> String {
        let leaf = self
            .file
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(self.file.as_str())
            .trim()
            .to_ascii_lowercase();
        format!("sound/{leaf}")
    }
}

/// A map's opener/plain pair (`SndDefineMapPlain`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapPlain {
    /// The map key as stored, lower-cased (`SndSystemInit.lua:78` stores `strlower(desc.Map)`).
    pub map: String,
    pub opener_id: Option<u32>,
    pub plain_id: Option<u32>,
    /// `OpenerWaitForCutscene`: hold the opener back until the cutscene ends
    /// (`SndSystemInit.lua:260-263`, `:276-283`).
    pub opener_waits_for_cutscene: bool,
}

/// One region of a map with its opener/loop pair (`SndDefineLocationTrack`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocationTrack {
    pub map: String,
    pub x: i32,
    pub y: i32,
    pub radius: i32,
    pub opener_id: u32,
    pub loop_id: u32,
}

/// A global music event (`SndGlobalEvent`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MusicEvent {
    /// `0`: the player entered a platform.
    PlatformEntered,
    /// `1`: a fake portal was traversed.
    Portal,
    /// `2`: the avatar died.
    AvatarDied,
    /// `3`: a cutscene ended.
    CutsceneEnded,
}

/// A transition effect (`SndTrackTransitions.lua:15-58`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectKind {
    /// `StartTo`: start the next track at `Start`.
    StartTo,
    /// `SetVolumeTo`: set the next track's volume.
    SetVolumeTo,
    /// `FadeFrom`: fade the current track.
    FadeFrom,
    /// `FadeTo`: fade the next track.
    FadeTo,
}

/// Where a `StartTo` begins the next track (`SndTrackTransitions.lua:20-38`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Skip {
    /// No `Skip`: play from the beginning.
    None,
    /// `Skip = "random"`: an arbitrary position in the file.
    Random,
    /// An exact position in milliseconds.
    At(i64),
    /// A position chosen in `[begin, end)`.
    Between(i64, i64),
    /// One of several choices, each of which may itself be a range.
    OneOf(Vec<Skip>),
}

impl Skip {
    /// The smallest position this skip can land on. A deterministic plan schedules with this: it
    /// is the **latest** of the possible next-transition times, so the plan never starts the next
    /// track earlier than a real random choice would. `Random` is `0`, i.e. unknown.
    pub fn min_ms(&self) -> i64 {
        match self {
            Skip::None | Skip::Random => 0,
            Skip::At(t) => *t,
            Skip::Between(a, _) => *a,
            Skip::OneOf(list) => list.iter().map(Skip::min_ms).min().unwrap_or(0),
        }
    }

    /// The largest position this skip can land on.
    pub fn max_ms(&self) -> i64 {
        match self {
            Skip::None | Skip::Random => 0,
            Skip::At(t) => *t,
            Skip::Between(_, b) => *b,
            Skip::OneOf(list) => list.iter().map(Skip::max_ms).max().unwrap_or(0),
        }
    }
}

/// One effect of a transition.
#[derive(Clone, Debug, PartialEq)]
pub struct Effect {
    pub kind: EffectKind,
    /// `Start`, in milliseconds, relative to the current track (or to now, when interrupting).
    pub start_ms: i64,
    /// `Stop`, in milliseconds. Equal to `start_ms` for the kinds that have none.
    pub stop_ms: i64,
    /// The target volume, in `[0, 1]` per the format's own note (`SndTrackTransitions.lua:43`).
    pub volume: f32,
    /// The `StartTo` skip.
    pub skip: Skip,
}

/// One transition (`SndAddTransition`).
#[derive(Clone, Debug, PartialEq)]
pub struct Transition {
    /// `From`: the file name of the track being left, or `None` for a generic entry.
    pub from: Option<String>,
    /// `To`: the file name of the track being entered, or `None` for a generic entry.
    pub to: Option<String>,
    /// `Interrupt`: the transition may start at any time inside the `From` track.
    pub interrupt: bool,
    pub effects: Vec<Effect>,
    /// The earliest `Start`/`FadeFrom` time, computed by `SndAddTransition`
    /// (`SndTransitionEngine.lua:9-19`).
    pub start_time_ms: i64,
}

/// What applying a transition produces (`SndStreamPlayTransition`).
#[derive(Clone, Debug, PartialEq)]
pub struct StreamPlan {
    /// When the next track starts, in milliseconds from now.
    pub start_at_ms: i64,
    /// Where in the next track playback begins.
    pub skip_to_ms: i64,
    /// The next track's base volume: the track's own `Volume` (`SetBaseVolume`,
    /// `SndTransitionEngine.lua:138`).
    pub base_volume: f32,
    /// The volume a `SetVolumeTo` effect sets before the incoming track's fades run (`None` when
    /// the transition has no such effect). The engine sets it *before* `StartTo`, so a transition
    /// that wants silence-then-ramp carries `Some(0.0)` here and a `FadeTo` in [`Self::fades`].
    pub initial_volume: Option<f32>,
    /// The fades to apply.
    pub fades: Vec<Fade>,
    /// `StreamNextTransition`: when to look for the next transition (`SndTransitionEngine.lua:236`).
    pub next_transition_ms: i64,
    /// `StreamLock`: until when no new stream may start (`SndTransitionEngine.lua:241`).
    pub lock_ms: i64,
    /// Whether a transition entry was found at all. `false` means the engine's default path
    /// (`SndSystemInit.lua:309-331`): a [`DEFAULT_GAP_MS`] pause after the current track ends.
    pub matched: bool,
}

/// One fade to apply.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fade {
    /// Whether the fade is on the outgoing or the incoming track.
    pub on_next: bool,
    pub start_ms: i64,
    pub stop_ms: i64,
    pub volume: f32,
    /// The `stop` argument `SndStreamPlayTransition` passes for the `From` track (`:208-210`).
    pub stop_playback: bool,
}

impl Transition {
    /// Apply this transition, as `SndStreamPlayTransition` does.
    ///
    /// `now_ms` is the engine clock, `stream_start_ms` when the current track started,
    /// `next_length_ms` the incoming track's length and `next_volume` its base volume.
    pub fn plan(
        &self,
        now_ms: i64,
        stream_start_ms: i64,
        next_length_ms: i64,
        next_volume: f32,
    ) -> StreamPlan {
        let mut start_at_ms = 0i64;
        let mut skip_to_ms = 0i64;
        let mut fades = Vec::new();
        let mut skip_applied = false;
        let mut initial_volume = None;
        for effect in &self.effects {
            match effect.kind {
                EffectKind::StartTo => {
                    // A normal transition is relative to the current track's start; an interrupt
                    // transition is relative to now (`SndTransitionEngine.lua:183-193`).
                    start_at_ms = if self.interrupt {
                        effect.start_ms
                    } else {
                        effect
                            .start_ms
                            .saturating_sub(now_ms.saturating_sub(stream_start_ms))
                    };
                    if !skip_applied {
                        // A random or ranged skip has no single position; the plan uses the
                        // smallest, which is the latest next-transition time (`Skip::min_ms`).
                        skip_to_ms = effect.skip.min_ms();
                        skip_applied = true;
                    }
                }
                EffectKind::FadeFrom | EffectKind::FadeTo => {
                    let on_next = effect.kind == EffectKind::FadeTo;
                    let offset = if self.interrupt {
                        if on_next {
                            skip_to_ms
                        } else {
                            // `s:GetPosition()` is the outgoing track's position; the caller
                            // owns it, and the plan reports the transition-relative times.
                            0
                        }
                    } else {
                        0
                    };
                    fades.push(Fade {
                        on_next,
                        start_ms: effect.start_ms.saturating_add(offset),
                        stop_ms: effect.stop_ms.saturating_add(offset),
                        volume: effect.volume,
                        stop_playback: !on_next,
                    });
                }
                // `To:SetVolume(effect.Volume)` before the fades run (`:221-223`); the last one
                // wins, as the effect list is applied in order.
                EffectKind::SetVolumeTo => initial_volume = Some(effect.volume),
            }
        }
        let delay = start_at_ms;
        // `StreamNextTransition = now + length + delay - 15000 - skipto`, floored at `now + delay`
        // (`SndTransitionEngine.lua:236-239`).
        let next_transition_ms = now_ms
            .saturating_add(next_length_ms)
            .saturating_add(delay)
            .saturating_sub(TRANSITION_LEAD_MS)
            .saturating_sub(skip_to_ms)
            .max(now_ms.saturating_add(delay));
        StreamPlan {
            start_at_ms,
            skip_to_ms,
            base_volume: next_volume,
            initial_volume,
            fades,
            next_transition_ms,
            lock_ms: now_ms
                .saturating_add(delay)
                .saturating_add(LOCK_AFTER_TRANSITION_MS),
            matched: true,
        }
    }
}

/// The plan for the engine's default path: no transition entry matched, so the next track starts
/// [`DEFAULT_GAP_MS`] after the current one ends (`SndSystemInit.lua:309-331`).
pub fn default_plan(
    now_ms: i64,
    remaining_ms: i64,
    next_length_ms: i64,
    next_volume: f32,
) -> StreamPlan {
    let delay = DEFAULT_GAP_MS.saturating_add(remaining_ms.max(0));
    let start_at_ms = now_ms.saturating_add(delay);
    StreamPlan {
        start_at_ms: delay,
        skip_to_ms: 0,
        base_volume: next_volume,
        initial_volume: None,
        fades: Vec::new(),
        next_transition_ms: start_at_ms
            .saturating_add(next_length_ms)
            .saturating_sub(TRANSITION_LEAD_MS)
            .max(start_at_ms),
        lock_ms: start_at_ms.saturating_add(LOCK_AFTER_START_MS),
        matched: false,
    }
}

/// The plan for starting from nothing (`SndSystemInit.lua:289-299`).
pub fn start_plan(now_ms: i64, length_ms: i64, volume: f32) -> StreamPlan {
    StreamPlan {
        start_at_ms: 0,
        skip_to_ms: 0,
        base_volume: volume,
        initial_volume: None,
        fades: Vec::new(),
        next_transition_ms: now_ms
            .saturating_add(length_ms)
            .saturating_sub(TRANSITION_LEAD_MS)
            .max(now_ms),
        lock_ms: now_ms.saturating_add(LOCK_AFTER_START_MS),
        matched: false,
    }
}

/// A choice among candidates. The engine uses `random()`; this project's randomness lives in the
/// sim's seeded RNG, so the choice is the caller's. The returned index is clamped to the range.
pub trait Pick {
    /// Pick an index in `0..len`. `len == 0` may not be asked.
    fn pick(&mut self, len: usize) -> usize;
}

/// The deterministic default: the first candidate. Among equal priorities this is a stated
/// tie-break of OURS (the engine's is Lua's unstable `sort`, `SndSystemInit.lua:312-314`).
#[derive(Clone, Copy, Debug, Default)]
pub struct FirstPick;

impl Pick for FirstPick {
    fn pick(&mut self, _len: usize) -> usize {
        0
    }
}

/// Why a track was chosen — one per `SndBuildTrackList` candidate source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackReason {
    MainMenu,
    Movie,
    Night,
    Plain,
    Combat,
    Opener,
    Location,
    Death,
}

/// What the caller knows about the world when it asks for a track (`SndBuildTrackList`'s inputs).
#[derive(Clone, Copy, Debug)]
pub struct SelectionInput<'a> {
    /// `MusicGameRunning`.
    pub game_running: bool,
    /// `MusicBinkRunning`.
    pub bink_running: bool,
    /// `MusicAvatarDead`.
    pub avatar_dead: bool,
    /// `SndMusic == 2`, the setting that enables the map's plain track.
    pub plain_music: bool,
    /// `MusicPlatformTime`, in `0..1`.
    pub platform_time: f32,
    /// `MusicAvatarPosition.Map`.
    pub map: Option<&'a str>,
    /// `(OpenerId, LoopId)` of the region the avatar stands in, when it stands in one
    /// (`SndGetLocationTrack`).
    pub region: Option<(u32, u32)>,
    /// `StreamTrack`: the track playing now.
    pub current_track: Option<u32>,
    /// `MusicCombatTrack`, decided by `SndSetCombatStatus`.
    pub combat_track: Option<u32>,
    /// `MusicEvents` for this update.
    pub events: &'a [MusicEvent],
}

/// What the rule decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    /// The chosen track, or `None` when no candidate exists.
    pub track: Option<u32>,
    /// The source that produced it.
    pub reason: Option<TrackReason>,
    /// The chosen track's type `Interrupts` the current type, so the engine switches now rather
    /// than at `StreamNextTransition` (`SndSystemInit.lua:321-323`).
    pub interrupts: bool,
}

/// The shipped track list, its transitions and the rules over them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StreamLibrary {
    types: BTreeMap<String, TrackType>,
    tracks: BTreeMap<u32, Track>,
    plains: BTreeMap<String, MapPlain>,
    regions: BTreeMap<String, Vec<LocationTrack>>,
    transitions: Vec<Transition>,
}

impl StreamLibrary {
    /// Parse the two shipped scripts: the track list (`SndTracks.lua`) and the transition table
    /// (`SndTrackTransitions.lua`). Order does not matter; a malformed call is skipped and
    /// counted in the returned count, never fatal (`AGENTS.md`, rule "No panics on input").
    pub fn from_scripts(track_list: &str, transitions: &str, flags: ScriptFlags) -> R<Self> {
        let mut library = Self::default();
        library.read_track_list(track_list, flags)?;
        library.read_transitions(transitions)?;
        Ok(library)
    }

    /// Parse `SndTracks.lua`.
    pub fn read_track_list(&mut self, text: &str, flags: ScriptFlags) -> R<()> {
        let calls = parse_calls(text, flags)?;
        for (name, fields) in calls {
            match name.as_str() {
                "SndAddTrackType" => self.add_type(&fields),
                "SndAddTrack" => self.add_track(&fields),
                "SndDefineMapPlain" => self.add_plain(&fields),
                "SndDefineLocationTrack" => self.add_region(&fields),
                _ => {}
            }
        }
        Ok(())
    }

    /// Add one **recorded** track-list call: the compiled-script path (`qa-reveal-r48`), when the
    /// shipped scripts are Lua bytecode and are run through `sf-lua` with a recording host
    /// instead of being read as source. The calls are the same four `read_track_list` dispatches;
    /// `fields` carries each table's named fields. Returns whether the name is one of them, so the
    /// caller can tell a sound-table call from a stub.
    pub fn add_track_call(&mut self, name: &str, fields: &[(String, ScriptArg)]) -> bool {
        let fields = script_fields(fields);
        match name {
            "SndAddTrackType" => self.add_type(&fields),
            "SndAddTrack" => self.add_track(&fields),
            "SndDefineMapPlain" => self.add_plain(&fields),
            "SndDefineLocationTrack" => self.add_region(&fields),
            _ => return false,
        }
        true
    }

    /// Add one **recorded** `SndAddTransition` call (the compiled-script path).
    pub fn add_transition_call(&mut self, fields: &[(String, ScriptArg)]) -> bool {
        if self.transitions.len() >= MAX_TRANSITIONS {
            return true;
        }
        if let Some(transition) = transition_from(&script_fields(fields)) {
            self.transitions.push(transition);
        }
        true
    }

    /// Parse `SndTrackTransitions.lua`.
    pub fn read_transitions(&mut self, text: &str) -> R<()> {
        let calls = parse_calls(text, ScriptFlags::platinum())?;
        for (name, fields) in calls {
            if name == "SndAddTransition" {
                if self.transitions.len() >= MAX_TRANSITIONS {
                    break;
                }
                if let Some(transition) = transition_from(&fields) {
                    self.transitions.push(transition);
                }
            }
        }
        Ok(())
    }

    /// The transitions, in file order.
    pub fn transitions(&self) -> &[Transition] {
        &self.transitions
    }

    /// The virtual path of every music track the list names (`sound/<file>`), sorted: the
    /// files the game plays as music, which the Opus converter encodes at the music rate.
    pub fn music_paths(&self) -> Vec<String> {
        let mut out: Vec<String> = self.tracks.values().map(Track::virtual_path).collect();
        out.sort();
        out.dedup();
        out
    }

    /// How many tracks were read.
    pub fn track_count(&self) -> usize {
        self.tracks.len()
    }

    /// Every track id, ascending (the entry-by-entry comparison of two libraries).
    pub fn track_ids(&self) -> Vec<u32> {
        self.tracks.keys().copied().collect()
    }

    /// Every track-type name, ascending.
    pub fn type_names(&self) -> Vec<String> {
        self.types.keys().cloned().collect()
    }

    /// Every map a plain (opener/plain pair) is defined for, ascending (the normalised keys).
    pub fn plain_maps(&self) -> Vec<String> {
        self.plains.keys().cloned().collect()
    }

    /// Every map a location region is defined for, ascending.
    pub fn region_maps(&self) -> Vec<String> {
        self.regions.keys().cloned().collect()
    }

    /// How many track types were read.
    pub fn type_count(&self) -> usize {
        self.types.len()
    }

    /// Whether the list is empty.
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty() && self.types.is_empty()
    }

    /// One track by its `Id`.
    pub fn track(&self, id: u32) -> Option<&Track> {
        self.tracks.get(&id)
    }

    /// One track type by name.
    pub fn track_type(&self, name: &str) -> Option<&TrackType> {
        self.types.get(name)
    }

    /// Every track `Id` of a type, in `Id` order.
    pub fn tracks_of_type(&self, name: &str) -> Vec<u32> {
        self.tracks
            .values()
            .filter(|t| t.track_type == name)
            .map(|t| t.id)
            .collect()
    }

    /// A map's opener/plain pair.
    pub fn plain_for(&self, map: &str) -> Option<&MapPlain> {
        self.plains.get(&map.trim().to_ascii_lowercase())
    }

    /// A map's regions.
    pub fn regions_for(&self, map: &str) -> &[LocationTrack] {
        self.regions
            .get(&map.trim().to_ascii_lowercase())
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// The region the avatar stands in, as its `(OpenerId, LoopId)` pair: the engine's
    /// `SndGetLocationTrack` (`SndSystemInit.lua:180-206`) over `SndAvatarInCircle`
    /// (`:131-149`), fed by `SndSetAvatarPosition(map, x, y)` (`:390-392`, called per frame
    /// from `CAppSound::Trigger` through `0x005BCEA0`, SOUND-01-28). A region matches when
    /// the squared distance from the avatar's cell to its centre is at most the squared
    /// radius; a region whose opener or loop is the track playing now matches with its
    /// radius grown by 10 cells (the script's hysteresis). When several regions match, the
    /// last one in file order wins (the script's `foreachi` overwrites its return value).
    /// Which of the pair plays - the opener, or the loop once the region's own track runs -
    /// is [`StreamLibrary::select`]'s rule, as in the script (`:196-200`).
    pub fn location_track(
        &self,
        map: &str,
        x: i32,
        y: i32,
        current_track: Option<u32>,
    ) -> Option<(u32, u32)> {
        let mut found = None;
        for region in self.regions_for(map) {
            let grown =
                current_track == Some(region.opener_id) || current_track == Some(region.loop_id);
            let radius = i128::from(region.radius) + if grown { 10 } else { 0 };
            let dx = i128::from(x) - i128::from(region.x);
            let dy = i128::from(y) - i128::from(region.y);
            if dx * dx + dy * dy <= radius * radius {
                found = Some((region.opener_id, region.loop_id));
            }
        }
        found
    }

    /// Whether a type may interrupt another (`StreamTrackTypes[new].Interrupts[current]`).
    pub fn interrupts(&self, new_type: &str, current_type: &str) -> bool {
        self.types
            .get(new_type)
            .map(|t| t.interrupts.contains(current_type))
            .unwrap_or(false)
    }

    /// Whether a track repeats: the transition table carries a self-entry for its file. This is
    /// the *only* loop mechanism in the data (see the module docs).
    pub fn is_loop(&self, id: u32) -> bool {
        let Some(track) = self.tracks.get(&id) else {
            return false;
        };
        self.is_file_loop(&track.file)
    }

    /// Whether a **file** repeats: a transition whose `From` and `To` are both it. This is the
    /// loop question asked without a track id, so a caller that only has the resolved cue's path
    /// (the playback front does) can still answer it.
    pub fn is_file_loop(&self, file: &str) -> bool {
        let file = file_key(file);
        self.transitions.iter().any(|t| {
            t.from.as_deref().map(file_key).as_deref() == Some(file.as_str())
                && t.to.as_deref().map(file_key).as_deref() == Some(file.as_str())
        })
    }

    /// The self-transition for a track, when it has one.
    pub fn loop_transition(&self, id: u32) -> Option<&Transition> {
        let track = self.tracks.get(&id)?;
        let file = file_key(&track.file);
        self.transitions.iter().find(|t| {
            t.from.as_deref().map(file_key).as_deref() == Some(file.as_str())
                && t.to.as_deref().map(file_key).as_deref() == Some(file.as_str())
        })
    }

    /// `SndStreamFindTransition`: the transition to use from `current` to `next`.
    ///
    /// The four buckets and their order are the script's (`SndTransitionEngine.lua:35-117`): an
    /// exact `From`+`To` match first, then a generic entry scored by how many of the two it names
    /// (`prio = from + 2·to`, the highest kept), then the same two with `Interrupt` set. Within a
    /// bucket the engine picks at random, so `pick` chooses.
    pub fn find_transition(
        &self,
        current: Option<u32>,
        next: u32,
        interrupt: bool,
        position_ms: i64,
        pick: &mut dyn Pick,
    ) -> Option<&Transition> {
        let current_file = current
            .and_then(|id| self.tracks.get(&id))
            .map(|t| file_key(&t.file));
        let next_file = self.tracks.get(&next).map(|t| file_key(&t.file));
        let next_file = next_file?;
        let in_time = |t: &&Transition| position_ms < t.start_time_ms;
        let exact = |t: &&Transition| {
            t.from.as_deref().map(file_key).as_deref() == current_file.as_deref()
                && t.to.as_deref().map(file_key).as_deref() == Some(next_file.as_str())
        };
        let generic = |t: &&Transition| {
            (t.from.is_none() || t.from.as_deref().map(file_key) == current_file)
                && (t.to.is_none()
                    || t.to.as_deref().map(file_key).as_deref() == Some(next_file.as_str()))
        };
        let mut possible: Vec<&Transition> = Vec::new();
        let mut possible_interrupt: Vec<&Transition> = Vec::new();
        let mut possible_generic: Vec<&Transition> = Vec::new();
        let mut possible_generic_interrupt: Vec<&Transition> = Vec::new();
        for t in &self.transitions {
            if exact(&t) {
                if t.interrupt {
                    possible_interrupt.push(t);
                }
                if in_time(&t) {
                    possible.push(t);
                }
            }
            if generic(&t) {
                if t.interrupt {
                    possible_generic_interrupt.push(t);
                }
                if in_time(&t) {
                    possible_generic.push(t);
                }
            }
        }
        // The generic bucket keeps only the highest `prio` (`SndTransitionEngine.lua:73-88`).
        let possible_generic = keep_best(possible_generic);
        let possible_generic_interrupt = keep_best(possible_generic_interrupt);

        let ordered: Vec<&Transition> = if interrupt {
            if !possible_interrupt.is_empty() {
                possible_interrupt
            } else {
                possible_generic_interrupt
            }
        } else if !possible.is_empty() {
            possible
        } else if !possible_generic.is_empty() {
            possible_generic
        } else if !possible_interrupt.is_empty() {
            possible_interrupt
        } else {
            possible_generic_interrupt
        };
        if ordered.is_empty() {
            return None;
        }
        let index = pick
            .pick(ordered.len())
            .min(ordered.len().saturating_sub(1));
        ordered.get(index).copied()
    }

    /// `SndBuildTrackList` + `SndStreamTransition`: which track plays next, and whether it
    /// interrupts.
    ///
    /// `last_start_ms` is when the current track's *type* last started (the `MindTheGap` clock);
    /// it is `None` when the type has never started. `now_ms` is the engine clock.
    pub fn select(
        &self,
        input: &SelectionInput<'_>,
        now_ms: i64,
        last_start_ms: Option<i64>,
        pick: &mut dyn Pick,
    ) -> Selection {
        let mut candidates: Vec<(u32, TrackReason)> = Vec::new();
        let push = |id: u32, reason: TrackReason, list: &mut Vec<(u32, TrackReason)>| {
            if self.tracks.contains_key(&id) {
                list.push((id, reason));
            }
        };

        if !input.game_running {
            if let Some(id) = self.random_of_type("MainMenu", pick) {
                push(id, TrackReason::MainMenu, &mut candidates);
            }
        }
        if input.bink_running {
            if let Some(id) = self.random_of_type("Movie", pick) {
                push(id, TrackReason::Movie, &mut candidates);
            }
        }
        if input.game_running && (input.platform_time < 0.16 || input.platform_time > 0.82) {
            if let Some(id) = self.random_of_type("Night", pick) {
                push(id, TrackReason::Night, &mut candidates);
            }
        }
        if input.game_running && !input.avatar_dead {
            let plain = input
                .map
                .and_then(|m| self.plain_for(m))
                .and_then(|p| p.plain_id)
                .filter(|_| input.plain_music);
            push(
                plain.unwrap_or(PLAIN_SILENCE_TRACK),
                TrackReason::Plain,
                &mut candidates,
            );
        }
        if input.game_running && !input.avatar_dead {
            if let Some(id) = input.combat_track {
                push(id, TrackReason::Combat, &mut candidates);
            }
        }
        for event in input.events {
            match event {
                MusicEvent::PlatformEntered | MusicEvent::Portal => {
                    let plain = input.map.and_then(|m| self.plain_for(m));
                    // Entering a platform holds the opener back when the map asks it to
                    // (`SndSystemInit.lua:260-263`); a fake portal never does.
                    let holds_back = *event == MusicEvent::PlatformEntered
                        && plain.map(|p| p.opener_waits_for_cutscene).unwrap_or(false);
                    if !holds_back {
                        if let Some(id) = plain.and_then(|p| p.opener_id) {
                            push(id, TrackReason::Opener, &mut candidates);
                        }
                    }
                }
                MusicEvent::AvatarDied => {
                    if let Some(id) = self.random_of_type("Death", pick) {
                        push(id, TrackReason::Death, &mut candidates);
                    }
                }
                MusicEvent::CutsceneEnded => {
                    let opener = input
                        .map
                        .and_then(|m| self.plain_for(m))
                        .filter(|p| p.opener_waits_for_cutscene)
                        .and_then(|p| p.opener_id);
                    if let Some(id) = opener {
                        push(id, TrackReason::Opener, &mut candidates);
                    }
                }
            }
        }
        if input.game_running && !input.avatar_dead {
            if let Some((opener, loop_id)) = input.region {
                let current = input.current_track;
                if current == Some(opener) || current == Some(loop_id) {
                    push(loop_id, TrackReason::Location, &mut candidates);
                } else {
                    push(opener, TrackReason::Location, &mut candidates);
                }
            }
        }

        // `MindTheGap`: a no-op on the shipped data, because no `SndAddTrackType` sets it.
        candidates.retain(|(id, _)| {
            let Some(track) = self.tracks.get(id) else {
                return false;
            };
            let Some(gap) = self
                .types
                .get(&track.track_type)
                .and_then(|t| t.mind_the_gap_ms)
            else {
                return true;
            };
            match last_start_ms {
                Some(start) => now_ms.saturating_sub(start) > gap,
                None => true,
            }
        });

        if candidates.is_empty() {
            return Selection {
                track: None,
                reason: None,
                interrupts: false,
            };
        }

        // Sort by priority, highest first; ties keep the lowest track id (OURS, stated).
        let priority_of = |id: u32| -> i32 {
            self.tracks
                .get(&id)
                .and_then(|t| self.types.get(&t.track_type))
                .map(|t| t.priority)
                .unwrap_or(0)
        };
        candidates.sort_by(|a, b| priority_of(b.0).cmp(&priority_of(a.0)).then(a.0.cmp(&b.0)));
        let Some((winner, reason)) = candidates.first().copied() else {
            return Selection {
                track: None,
                reason: None,
                interrupts: false,
            };
        };
        let interrupts = match (input.current_track, self.tracks.get(&winner)) {
            (Some(current), Some(next)) if current != winner => self
                .tracks
                .get(&current)
                .map(|c| self.interrupts(&next.track_type, &c.track_type))
                .unwrap_or(false),
            _ => false,
        };
        Selection {
            track: Some(winner),
            reason: Some(reason),
            interrupts,
        }
    }

    /// `SndFindTrackByType`: one track of a type, chosen by `pick`.
    fn random_of_type(&self, name: &str, pick: &mut dyn Pick) -> Option<u32> {
        let set = self.tracks_of_type(name);
        if set.is_empty() {
            return None;
        }
        let index = pick.pick(set.len()).min(set.len().saturating_sub(1));
        set.get(index).copied()
    }

    fn add_type(&mut self, fields: &Fields) {
        if self.types.len() >= MAX_TRACK_TYPES {
            return;
        }
        let Some(name) = fields.get("Name").and_then(Value::as_str) else {
            return;
        };
        let interrupts = fields
            .get("Interrupts")
            .and_then(Value::as_list)
            .map(|list| {
                list.iter()
                    .take(MAX_INTERRUPTS_PER_TYPE)
                    .filter_map(Value::as_str)
                    .map(|s| s.to_string())
                    .collect()
            })
            .unwrap_or_default();
        let priority = fields
            .get("Priority")
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok())
            .unwrap_or(0);
        self.types.insert(
            name.to_string(),
            TrackType {
                name: name.to_string(),
                priority,
                interrupts,
                mind_the_gap_ms: fields.get("MindTheGap").and_then(Value::as_i64),
            },
        );
    }

    fn add_track(&mut self, fields: &Fields) {
        if self.tracks.len() >= MAX_TRACKS {
            return;
        }
        let Some(id) = fields.get("Id").and_then(Value::as_u32) else {
            return;
        };
        let Some(file) = fields.get("File").and_then(Value::as_str) else {
            return;
        };
        let Some(track_type) = fields.get("Type").and_then(Value::as_str) else {
            return;
        };
        // `SndAddTrack` rejects a track whose type is unknown (`SndSystemInit.lua:54-58`).
        if !self.types.contains_key(track_type) {
            return;
        }
        let volume = fields
            .get("Volume")
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(1.0);
        self.tracks.insert(
            id,
            Track {
                id,
                file: file.to_string(),
                track_type: track_type.to_string(),
                volume,
            },
        );
    }

    fn add_plain(&mut self, fields: &Fields) {
        let Some(map) = fields.get("Map").and_then(Value::as_str) else {
            return;
        };
        let key = map.trim().to_ascii_lowercase();
        let opener_id = fields.get("OpenerId").and_then(Value::as_u32);
        let plain_id = fields.get("PlainId").and_then(Value::as_u32);
        // `SndDefineMapPlain` asserts the ids are within the track list; an id the list does not
        // carry is dropped rather than carried as a dangling reference.
        let opener_id = opener_id.filter(|id| self.tracks.contains_key(id));
        let plain_id = plain_id.filter(|id| self.tracks.contains_key(id));
        let opener_waits_for_cutscene = fields
            .get("OpenerWaitForCutscene")
            .and_then(Value::as_i64)
            .map(|v| v != 0)
            .unwrap_or(false);
        self.plains.insert(
            key.clone(),
            MapPlain {
                map: key,
                opener_id,
                plain_id,
                opener_waits_for_cutscene,
            },
        );
    }

    fn add_region(&mut self, fields: &Fields) {
        let Some(map) = fields.get("Map").and_then(Value::as_str) else {
            return;
        };
        let Some(opener_id) = fields.get("OpenerId").and_then(Value::as_u32) else {
            return;
        };
        let Some(loop_id) = fields.get("LoopId").and_then(Value::as_u32) else {
            return;
        };
        let (Some(x), Some(y), Some(radius)) = (
            fields.get("X").and_then(Value::as_i64),
            fields.get("Y").and_then(Value::as_i64),
            fields.get("Radius").and_then(Value::as_i64),
        ) else {
            return;
        };
        let (Ok(x), Ok(y), Ok(radius)) =
            (i32::try_from(x), i32::try_from(y), i32::try_from(radius))
        else {
            return;
        };
        let key = map.trim().to_ascii_lowercase();
        let entry = self.regions.entry(key).or_default();
        if entry.len() < MAX_TRANSITIONS {
            entry.push(LocationTrack {
                map: map.to_string(),
                x,
                y,
                radius,
                opener_id,
                loop_id,
            });
        }
    }
}

/// The key a transition's `From`/`To` and a track's `File` are compared under: the leaf, folded
/// to lower case (`SndStreamFindTransition` compares the raw `File` strings, and the shipped
/// table spells them the same way; folding makes the comparison robust to case).
fn file_key(name: &str) -> String {
    name.rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .trim()
        .to_ascii_lowercase()
}

/// The generic-transition bucket keeps only the entries that name the most endpoints
/// (`prio = from + 2·to`, `SndTransitionEngine.lua:73-88`).
fn keep_best(list: Vec<&Transition>) -> Vec<&Transition> {
    let score = |t: &Transition| i32::from(t.from.is_some()) + 2 * i32::from(t.to.is_some());
    let best = list.iter().map(|t| score(t)).max().unwrap_or(-1);
    list.into_iter().filter(|t| score(t) == best).collect()
}

fn transition_from(fields: &Fields) -> Option<Transition> {
    let from = fields
        .get("From")
        .and_then(Value::as_str)
        .map(str::to_string);
    let to = fields.get("To").and_then(Value::as_str).map(str::to_string);
    let interrupt = fields
        .get("Interrupt")
        .and_then(Value::as_i64)
        .map(|v| v != 0)
        .unwrap_or(false);
    let mut effects: Vec<Effect> = Vec::new();
    if let Some(list) = fields.get("Effects").and_then(Value::as_list) {
        for item in list.iter().take(MAX_EFFECTS_PER_TRANSITION) {
            let Some(table) = item.as_table() else {
                continue;
            };
            let Some(kind) = table.get("Type").and_then(Value::as_str) else {
                continue;
            };
            let kind = match kind {
                "StartTo" => EffectKind::StartTo,
                "SetVolumeTo" => EffectKind::SetVolumeTo,
                "FadeFrom" => EffectKind::FadeFrom,
                "FadeTo" => EffectKind::FadeTo,
                _ => continue,
            };
            let start_ms = table.get("Start").and_then(Value::as_ms).unwrap_or(0);
            let stop_ms = table.get("Stop").and_then(Value::as_ms).unwrap_or(start_ms);
            let volume = table
                .get("Volume")
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .filter(|v| v.is_finite())
                .unwrap_or(1.0);
            let skip = table.get("Skip").map(skip_from).unwrap_or(Skip::None);
            effects.push(Effect {
                kind,
                start_ms,
                stop_ms,
                volume,
                skip,
            });
        }
    }
    // `SndAddTransition` computes the earliest start time (`SndTransitionEngine.lua:9-19`).
    let start_time_ms = effects
        .iter()
        .filter(|e| e.kind == EffectKind::StartTo || e.kind == EffectKind::FadeFrom)
        .map(|e| e.start_ms)
        .min()
        .unwrap_or(10_000_000);
    Some(Transition {
        from,
        to,
        interrupt,
        effects,
        start_time_ms,
    })
}

/// A value recorded from a **running** script (the compiled-script path, `qa-reveal-r48`): the
/// same shapes [`StreamLibrary::read_track_list`] parses from source, fed from a chunk's calls by
/// a recording host instead of by the text parser.
#[derive(Clone, Debug, PartialEq)]
pub enum ScriptArg {
    /// A number (Lua 4.0 has one number type).
    Num(f64),
    /// A string.
    Text(String),
    /// A bare identifier the source parser would leave unresolved (`TRUE`, an unknown global).
    Ident(String),
    /// A positional table (`Interrupts = { "Combat", "Battle" }`).
    List(Vec<ScriptArg>),
    /// A named record (`{ Id = 1, File = "x.mp3" }`), in the call's field order.
    Fields(Vec<(String, ScriptArg)>),
}

/// A recorded field list as the parser's own field map.
fn script_fields(fields: &[(String, ScriptArg)]) -> Fields {
    fields
        .iter()
        .map(|(key, value)| (key.clone(), script_value(value)))
        .collect()
}

/// A recorded value as the parser's own value, so a recorded call and the same source call land
/// in the library identically.
fn script_value(arg: &ScriptArg) -> Value {
    match arg {
        ScriptArg::Num(n) => Value::Num(*n),
        ScriptArg::Text(s) => Value::Str(s.clone()),
        ScriptArg::Ident(s) => Value::Ident(s.clone()),
        ScriptArg::List(items) => Value::Table(Table {
            named: Fields::new(),
            positional: items.iter().map(script_value).collect(),
            calls: Vec::new(),
        }),
        ScriptArg::Fields(pairs) => Value::Table(Table {
            named: script_fields(pairs),
            positional: Vec::new(),
            calls: Vec::new(),
        }),
    }
}

/// A `Skip` value (`SndTrackTransitions.lua:20-38`): a scalar is an exact position, a two-element
/// list inside a list is a range, a list is a set of choices.
fn skip_from(value: &Value) -> Skip {
    match value {
        Value::Str(s) if s.eq_ignore_ascii_case("random") => Skip::Random,
        Value::Table(t) => {
            let mut choices: Vec<Skip> = Vec::new();
            for item in t.positional.iter().take(MAX_SKIP_ENTRIES) {
                match item {
                    Value::Table(inner) => {
                        let (Some(a), Some(b)) = (
                            inner.positional.first().and_then(Value::as_ms),
                            inner.positional.get(1).and_then(Value::as_ms),
                        ) else {
                            continue;
                        };
                        choices.push(Skip::Between(a, b));
                    }
                    other => {
                        if let Some(t) = other.as_ms() {
                            choices.push(Skip::At(t));
                        }
                    }
                }
            }
            match choices.len() {
                0 => Skip::None,
                1 => choices.into_iter().next().unwrap_or(Skip::None),
                _ => Skip::OneOf(choices),
            }
        }
        other => match other.as_ms() {
            Some(t) => Skip::At(t),
            None => Skip::None,
        },
    }
}

// --- the declarative script subset -----------------------------------------------------------------

/// A parsed value: only the shapes the two shipped files use.
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Num(f64),
    Str(String),
    Table(Table),
    Call { name: String, args: Vec<Value> },
    Ident(String),
}

/// A table literal. Lua has one table type; the shipped data uses it in two ways — a **named**
/// record (`{ Type = "StartTo", Start = ms(0,0,300) }`) and a **positional list**
/// (`Interrupts = { "MainMenu", "Combat" }`) — so both are kept, and a reader asks for the one it
/// means. A table that mixes the two keeps both, which is faithful and never silently lossy.
///
/// Calls that appear *inside* a table (`Actions = { Say{…}, Answer{…} }`) are kept in `calls`:
/// the dialogue actions are nested that way, and a reader that could not see them would miss the
/// whole PC class.
#[derive(Clone, Debug, Default, PartialEq)]
struct Table {
    named: Fields,
    positional: Vec<Value>,
    calls: Vec<(String, Fields)>,
}

type Fields = BTreeMap<String, Value>;

impl Value {
    fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }

    fn as_i64(&self) -> Option<i64> {
        self.as_f64().and_then(|v| {
            if v.is_finite() && v.abs() < 9.0e15 {
                Some(v as i64)
            } else {
                None
            }
        })
    }

    fn as_u32(&self) -> Option<u32> {
        self.as_i64().and_then(|v| u32::try_from(v).ok())
    }

    /// The positional entries of a table literal, when it has any.
    fn as_list(&self) -> Option<&[Value]> {
        match self {
            Value::Table(t) if !t.positional.is_empty() => Some(t.positional.as_slice()),
            _ => None,
        }
    }

    /// The named fields of a table literal.
    fn as_table(&self) -> Option<&Fields> {
        match self {
            Value::Table(t) => Some(&t.named),
            _ => None,
        }
    }

    /// A time in milliseconds: a number, or `ms(a,b,c)` (`SndSystemInit.lua:8-10`).
    fn as_ms(&self) -> Option<i64> {
        match self {
            Value::Num(n) => {
                if n.is_finite() && n.abs() < 9.0e15 {
                    Some(*n as i64)
                } else {
                    None
                }
            }
            Value::Call { name, args } if name == "ms" => {
                let a = args.first().and_then(Value::as_i64)?;
                let b = args.get(1).and_then(Value::as_i64).unwrap_or(0);
                let c = args.get(2).and_then(Value::as_i64).unwrap_or(0);
                Some(ms(a, b, c))
            }
            _ => None,
        }
    }
}

/// Parse every declarative call in a shipped script. Unknown statements are skipped, so the same
/// function reads both files.
fn parse_calls(text: &str, flags: ScriptFlags) -> R<Vec<(String, Fields)>> {
    if text.len() > MAX_SCRIPT_BYTES {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "stream script: {} bytes exceeds the {MAX_SCRIPT_BYTES} bound",
            text.len()
        )));
    }
    let mut parser = Parser::new(text);
    let mut out: Vec<(String, Fields)> = Vec::new();
    parser.statements(flags, &mut out, 0)?;
    Ok(out)
}

/// A declarative call found anywhere in a shipped script, with its **scalar** named fields
/// rendered as text. Nested calls are reported too: a dialogue's `Tag` lives inside
/// `OnBeginDialog{ Actions = { Answer{ Tag = "…" } } }`, so a reader that only saw statement-level
/// calls would miss the whole PC class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclCall {
    /// The call's name (`Answer`, `Say`, `SndAddTrack`, …).
    pub name: String,
    /// The named fields whose value is a scalar, rendered as text.
    pub fields: BTreeMap<String, String>,
}

/// The most calls one script may report.
pub const MAX_DECL_CALLS: usize = 200_000;

/// Every declarative call in a script — statement-level and nested — with its scalar fields.
pub fn declarative_calls(text: &str, flags: ScriptFlags) -> R<Vec<DeclCall>> {
    let calls = parse_calls(text, flags)?;
    let mut out: Vec<DeclCall> = Vec::new();
    for (name, fields) in &calls {
        collect_calls(name, fields, 0, &mut out);
        if out.len() >= MAX_DECL_CALLS {
            break;
        }
    }
    Ok(out)
}

fn collect_calls(name: &str, fields: &Fields, depth: usize, out: &mut Vec<DeclCall>) {
    if depth > MAX_NESTING || out.len() >= MAX_DECL_CALLS {
        return;
    }
    let scalars = fields
        .iter()
        .filter_map(|(key, value)| scalar_text(value).map(|text| (key.clone(), text)))
        .collect();
    out.push(DeclCall {
        name: name.to_string(),
        fields: scalars,
    });
    for value in fields.values() {
        walk_value(value, depth.saturating_add(1), out);
    }
}

fn walk_value(value: &Value, depth: usize, out: &mut Vec<DeclCall>) {
    if depth > MAX_NESTING || out.len() >= MAX_DECL_CALLS {
        return;
    }
    if let Value::Table(table) = value {
        for (name, fields) in &table.calls {
            collect_calls(name, fields, depth.saturating_add(1), out);
        }
        for item in &table.positional {
            walk_value(item, depth.saturating_add(1), out);
        }
        for item in table.named.values() {
            walk_value(item, depth.saturating_add(1), out);
        }
    }
}

fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::Str(s) => Some(s.clone()),
        Value::Num(n) => Some(format!("{n}")),
        Value::Ident(i) => Some(i.clone()),
        _ => None,
    }
}

struct Parser<'a> {
    text: &'a [u8],
    pos: usize,
    steps: usize,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text: text.as_bytes(),
            pos: 0,
            steps: 0,
        }
    }

    fn step(&mut self) -> R<()> {
        self.steps = self.steps.saturating_add(1);
        if self.steps > MAX_PARSE_STEPS {
            return Err(Error::new(ErrorKind::Limit)
                .context(format!("stream script: over {MAX_PARSE_STEPS} parse steps")));
        }
        Ok(())
    }

    fn peek(&self) -> Option<u8> {
        self.text.get(self.pos).copied()
    }

    fn peek_at(&self, ahead: usize) -> Option<u8> {
        self.text.get(self.pos.saturating_add(ahead)).copied()
    }

    fn bump(&mut self) {
        self.pos = self.pos.saturating_add(1);
    }

    /// Skip whitespace, `--` line comments and `--[[ … ]]` block comments, and `[[ … ]]` long
    /// strings appearing where a value is not expected.
    fn trivia(&mut self) {
        loop {
            match self.peek() {
                Some(b) if b.is_ascii_whitespace() => self.bump(),
                Some(b'-') if self.peek_at(1) == Some(b'-') => {
                    self.bump();
                    self.bump();
                    if self.peek() == Some(b'[') && self.peek_at(1) == Some(b'[') {
                        self.skip_long_string();
                    } else {
                        while let Some(b) = self.peek() {
                            if b == b'\n' {
                                break;
                            }
                            self.bump();
                        }
                    }
                }
                _ => return,
            }
        }
    }

    fn skip_long_string(&mut self) {
        // Consume the opening `[[`.
        self.bump();
        self.bump();
        while let Some(b) = self.peek() {
            if b == b']' && self.peek_at(1) == Some(b']') {
                self.bump();
                self.bump();
                return;
            }
            self.bump();
        }
    }

    fn ident(&mut self) -> Option<String> {
        let start = self.pos;
        let first = self.peek()?;
        if !(first.is_ascii_alphabetic() || first == b'_') {
            return None;
        }
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || b == b'_' {
                self.bump();
            } else {
                break;
            }
        }
        let slice = self.text.get(start..self.pos)?;
        Some(String::from_utf8_lossy(slice).into_owned())
    }

    fn peek_ident(&mut self) -> Option<String> {
        let save = self.pos;
        let word = self.ident();
        self.pos = save;
        word
    }

    /// Parse statements until a terminator (`elseif`/`else`/`end`) or the end of input.
    fn statements(
        &mut self,
        flags: ScriptFlags,
        out: &mut Vec<(String, Fields)>,
        depth: usize,
    ) -> R<()> {
        if depth > MAX_NESTING {
            return Err(Error::new(ErrorKind::Limit)
                .context(format!("stream script: nesting over {MAX_NESTING}")));
        }
        loop {
            self.step()?;
            self.trivia();
            let Some(word) = self.peek_ident() else {
                return Ok(());
            };
            match word.as_str() {
                "if" => self.conditional(flags, out, depth)?,
                "elseif" | "else" | "end" | "until" => return Ok(()),
                "function" => self.function_body(flags, out, depth)?,
                "local" | "return" | "do" | "while" | "for" | "repeat" => {
                    self.skip_statement(flags, depth)?
                }
                _ => {
                    let _ = self.ident();
                    self.trivia();
                    match self.peek() {
                        Some(b'{') => {
                            let parsed = self.table(flags, depth.saturating_add(1))?;
                            out.push((word, parsed.named));
                        }
                        Some(b'=') => self.skip_statement(flags, depth)?,
                        Some(b'(') => self.skip_call_args()?,
                        _ => {}
                    }
                }
            }
        }
    }

    /// `if <ident> then … elseif <ident> then … else … end`, chosen by `flags`. A condition this
    /// build does not model is false.
    fn conditional(
        &mut self,
        flags: ScriptFlags,
        out: &mut Vec<(String, Fields)>,
        depth: usize,
    ) -> R<()> {
        let _ = self.ident(); // `if`
        let mut chosen: Vec<(String, Fields)> = Vec::new();
        let mut taken = false;
        let first = self.condition(flags)?;
        let mut branch: Vec<(String, Fields)> = Vec::new();
        self.statements(flags, &mut branch, depth.saturating_add(1))?;
        if first {
            chosen = branch;
            taken = true;
        }
        loop {
            self.trivia();
            let Some(word) = self.peek_ident() else {
                break;
            };
            match word.as_str() {
                "elseif" => {
                    let _ = self.ident();
                    let cond = self.condition(flags)?;
                    let mut branch: Vec<(String, Fields)> = Vec::new();
                    self.statements(flags, &mut branch, depth.saturating_add(1))?;
                    if cond && !taken {
                        chosen = branch;
                        taken = true;
                    }
                }
                "else" => {
                    let _ = self.ident();
                    let mut branch: Vec<(String, Fields)> = Vec::new();
                    self.statements(flags, &mut branch, depth.saturating_add(1))?;
                    if !taken {
                        chosen = branch;
                        taken = true;
                    }
                }
                _ => break,
            }
        }
        self.trivia();
        if self.peek_ident().as_deref() == Some("end") {
            let _ = self.ident();
        }
        out.extend(chosen);
        Ok(())
    }

    /// `[not] <ident> then`.
    fn condition(&mut self, flags: ScriptFlags) -> R<bool> {
        self.trivia();
        let mut negated = false;
        if self.peek_ident().as_deref() == Some("not") {
            let _ = self.ident();
            negated = true;
        }
        self.trivia();
        let value = match self.ident() {
            Some(name) => flags.get(&name).unwrap_or(false),
            None => false,
        };
        self.trivia();
        if self.peek_ident().as_deref() == Some("then") {
            let _ = self.ident();
        }
        Ok(value ^ negated)
    }

    /// Skip a statement that is not a declarative call: an assignment, a `local`, or a loop head.
    /// The value may be a long string, a table or a call, so it is parsed and dropped.
    fn skip_statement(&mut self, flags: ScriptFlags, depth: usize) -> R<()> {
        if depth > MAX_NESTING {
            return Ok(());
        }
        loop {
            self.step()?;
            self.trivia();
            match self.peek() {
                Some(b'\n') | None => return Ok(()),
                Some(b';') => return Ok(()),
                Some(b'=') => {
                    self.bump();
                    self.trivia();
                    let _ = self.value(flags, depth.saturating_add(1))?;
                    return Ok(());
                }
                Some(b'{') => {
                    let _ = self.table(flags, depth.saturating_add(1))?;
                    return Ok(());
                }
                Some(b'(') => {
                    self.skip_call_args()?;
                    return Ok(());
                }
                Some(_) => self.bump(),
            }
        }
    }

    /// A function body: `function [Name] ( params ) … end`. The body is **parsed**, not skipped,
    /// because the dialogue scripts put every `OnBeginDialog{…}` inside
    /// `function CreateStateMachine(…) … end`.
    fn function_body(
        &mut self,
        flags: ScriptFlags,
        out: &mut Vec<(String, Fields)>,
        depth: usize,
    ) -> R<()> {
        let _ = self.ident(); // `function`
        self.trivia();
        // `function Name(...)`: consume the name.
        if self.peek_ident().is_some() {
            let _ = self.ident();
            self.trivia();
        }
        if self.peek() == Some(b'(') {
            self.skip_call_args()?;
        }
        self.statements(flags, out, depth.saturating_add(1))?;
        self.trivia();
        if self.peek_ident().as_deref() == Some("end") {
            let _ = self.ident();
        }
        Ok(())
    }

    fn skip_call_args(&mut self) -> R<()> {
        let mut depth = 0i32;
        loop {
            self.step()?;
            match self.peek() {
                None => return Ok(()),
                Some(b'(') => {
                    depth = depth.saturating_add(1);
                    self.bump();
                }
                Some(b')') => {
                    depth = depth.saturating_sub(1);
                    self.bump();
                    if depth <= 0 {
                        return Ok(());
                    }
                }
                Some(b'"') | Some(b'\'') => {
                    let _ = self.string();
                }
                Some(_) => self.bump(),
            }
        }
    }

    /// A table literal `{ … }`: named fields and positional entries, both kept.
    fn table(&mut self, flags: ScriptFlags, depth: usize) -> R<Table> {
        let mut out = Table::default();
        if depth > MAX_NESTING {
            return Ok(out);
        }
        self.trivia();
        if self.peek() != Some(b'{') {
            return Ok(out);
        }
        self.bump();
        loop {
            self.step()?;
            self.trivia();
            match self.peek() {
                None => return Ok(out),
                Some(b'}') => {
                    self.bump();
                    return Ok(out);
                }
                Some(b',') | Some(b';') => self.bump(),
                Some(b'[') => {
                    // `[expr] = value`: a computed key. Parsed and dropped.
                    let mut depth = 0i32;
                    loop {
                        match self.peek() {
                            None => break,
                            Some(b'[') => {
                                depth = depth.saturating_add(1);
                                self.bump();
                            }
                            Some(b']') => {
                                depth = depth.saturating_sub(1);
                                self.bump();
                                if depth <= 0 {
                                    break;
                                }
                            }
                            Some(_) => self.bump(),
                        }
                    }
                }
                _ => {
                    // `key = value` first; then a nested `Name{…}` / `Name(…)` call; anything
                    // else is a positional entry.
                    let save = self.pos;
                    if let Some(key) = self.ident() {
                        self.trivia();
                        match self.peek() {
                            Some(b'=') => {
                                self.bump();
                                self.trivia();
                                if let Some(value) = self.value(flags, depth.saturating_add(1))? {
                                    out.named.insert(key, value);
                                }
                                continue;
                            }
                            Some(b'{') => {
                                let parsed = self.table(flags, depth.saturating_add(1))?;
                                if out.calls.len() < MAX_SKIP_ENTRIES {
                                    out.calls.push((key, parsed.named));
                                }
                                continue;
                            }
                            Some(b'(') => {
                                let args = self.call_args(flags, depth.saturating_add(1))?;
                                if out.positional.len() < MAX_SKIP_ENTRIES {
                                    out.positional.push(Value::Call { name: key, args });
                                }
                                continue;
                            }
                            _ => {}
                        }
                    }
                    self.pos = save;
                    if let Some(value) = self.value(flags, depth.saturating_add(1))? {
                        if out.positional.len() < MAX_SKIP_ENTRIES {
                            out.positional.push(value);
                        }
                    } else {
                        self.bump();
                    }
                }
            }
        }
    }

    fn value(&mut self, flags: ScriptFlags, depth: usize) -> R<Option<Value>> {
        self.step()?;
        if depth > MAX_NESTING {
            return Ok(None);
        }
        self.trivia();
        match self.peek() {
            Some(b'"') | Some(b'\'') => Ok(self.string().map(Value::Str)),
            Some(b'{') => Ok(Some(Value::Table(
                self.table(flags, depth.saturating_add(1))?,
            ))),
            Some(b'[') if self.peek_at(1) == Some(b'[') => {
                self.skip_long_string();
                Ok(Some(Value::Str(String::new())))
            }
            Some(b'-') | Some(b'0'..=b'9') => Ok(self.number().map(Value::Num)),
            Some(b) if b.is_ascii_alphabetic() || b == b'_' => {
                let Some(word) = self.ident() else {
                    return Ok(None);
                };
                self.trivia();
                if self.peek() == Some(b'(') {
                    let args = self.call_args(flags, depth)?;
                    return Ok(Some(Value::Call { name: word, args }));
                }
                Ok(Some(match word.as_str() {
                    "nil" => Value::Ident(word),
                    "true" | "TRUE" => Value::Num(1.0),
                    "false" | "FALSE" => Value::Num(0.0),
                    _ => Value::Ident(word),
                }))
            }
            _ => {
                self.bump();
                Ok(None)
            }
        }
    }

    /// `(a, b, c)` — positional arguments only, which is all `ms(...)` uses.
    fn call_args(&mut self, flags: ScriptFlags, depth: usize) -> R<Vec<Value>> {
        let mut args: Vec<Value> = Vec::new();
        if self.peek() != Some(b'(') {
            return Ok(args);
        }
        self.bump();
        loop {
            self.step()?;
            self.trivia();
            match self.peek() {
                None => return Ok(args),
                Some(b')') => {
                    self.bump();
                    return Ok(args);
                }
                Some(b',') => self.bump(),
                _ => {
                    if let Some(value) = self.value(flags, depth.saturating_add(1))? {
                        if args.len() < MAX_SKIP_ENTRIES {
                            args.push(value);
                        }
                    } else {
                        self.bump();
                    }
                }
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        let quote = self.peek()?;
        if quote != b'"' && quote != b'\'' {
            return None;
        }
        self.bump();
        let mut out: Vec<u8> = Vec::new();
        while let Some(b) = self.peek() {
            if b == b'\\' {
                self.bump();
                if let Some(escaped) = self.peek() {
                    out.push(escaped);
                    self.bump();
                }
                continue;
            }
            if b == quote {
                self.bump();
                return Some(String::from_utf8_lossy(&out).into_owned());
            }
            out.push(b);
            self.bump();
        }
        Some(String::from_utf8_lossy(&out).into_owned())
    }

    fn number(&mut self) -> Option<f64> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.bump();
        }
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() || b == b'.' {
                self.bump();
            } else {
                break;
            }
        }
        let slice = self.text.get(start..self.pos)?;
        String::from_utf8_lossy(slice).parse::<f64>().ok()
    }
}
