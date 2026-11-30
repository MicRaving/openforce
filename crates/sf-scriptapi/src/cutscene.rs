// SPDX-License-Identifier: GPL-3.0-or-later
//! Scripted cutscenes as the sim runs them (`docs/spec/CUTSCENE-01.md`).
//!
//! A cutscene is an ordinary state machine (`CreateCutScene` in `GdsCameraHelper.lua` builds a
//! chain of states joined by timer transitions), so the pump already runs it. This module holds
//! what its actions leave for the rest of the game:
//!
//! * the **cutscene flag** (`CGdsCutScene`, message 0x1F9D): letterbox, HUD hidden, world clicks
//!   ignored while it is set (CUTSCENE-01-03);
//! * the **camera scripts** (`CGdsExecuteCameraScript`): the presentation plays them; the sim
//!   only publishes the program text and the tick it reached the client (CUTSCENE-01-04);
//! * the **subtitle lines** (`CGdsCutSceneText`) and the **speech clock** that answers
//!   `CGdsIsSpeechPlaying` (CUTSCENE-01-05). The engine asks the sound system; here the length of
//!   the line's clip, read from the install, decides, so a replay is deterministic;
//! * the **script effects** (`CGdsSetEffect` / `CGdsStopEffect`) as a table the renderer reads:
//!   on figures, on objects (a monument's script id) and on map positions (EFFECT-01-15).

use std::collections::BTreeMap;

/// Ticks a line keeps the speaker talking after its clip ends.
///
/// [trace T-001] Across the 19 lines of the Greyfell opening the speaker's IS_TALKING flag lasts
/// `round(clip seconds * 10) + 5` ticks (17 lines exact, 2 one tick longer). Where the five ticks
/// come from (a fixed tail of the speech player, or the request/answer round trip of
/// `CGdsIsSpeechPlaying`) is open.
pub const SPEECH_TAIL_TICKS: u64 = 5;

/// One subtitle line of a cutscene.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CutLine {
    /// The tick the line reached the client (speech starts).
    pub tick: u64,
    /// The speaker's npc id (0 = the avatar).
    pub npc: u32,
    /// The figure slot of the speaker, when it is on the map.
    pub slot: Option<u16>,
    /// The speech and text key.
    pub tag: String,
    /// The script's own (German) text, the fallback when the tag has no localised text.
    pub text: String,
    pub colour: u32,
    /// The first tick the speech is no longer playing.
    pub until: u64,
}

/// A camera program the scripts sent to the client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraCue {
    /// The tick the program reached the client.
    pub tick: u64,
    /// The program text (`Camera:ScriptReset() ...`), as the script built it.
    pub script: String,
}

/// A script effect (`SetEffect`) on a figure, an object or a map position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FigureEffect {
    /// The effect's name in `EffectList` (`SimpleInvis`), or its number when the list has none.
    pub name: String,
    /// Its number (`EffectList`, from 1000): the drawing side's key.
    pub number: u32,
    pub since: u64,
    /// The first tick the effect is over; `None` for an effect without a length.
    pub until: Option<u64>,
    /// The tick `StopEffect` stopped it: it fades out over the next 30 ticks
    /// (`sf_game::effects::FADE_TICKS`) and is then gone.
    pub stopped: Option<u64>,
}

impl FigureEffect {
    /// Whether it runs at `tick` (started, not run out, not stopped).
    pub fn runs(&self, tick: u64) -> bool {
        self.stopped.is_none() && self.until.is_none_or(|u| tick < u)
    }

    fn gone(&self, tick: u64) -> bool {
        self.until.is_some_and(|u| tick >= u)
            || self
                .stopped
                .is_some_and(|s| tick >= s + sf_game::effects::FADE_TICKS)
    }
}

/// What a cutscene changed, in the order it happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CutsceneEvent {
    Begin { tick: u64 },
    End { tick: u64 },
    Camera(CameraCue),
    Line(CutLine),
}

/// The cutscene part of the pump's state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cutscene {
    /// The tick the running cutscene began; `None` outside a cutscene.
    pub since: Option<u64>,
    /// The latest camera program (kept after the cutscene ends: the camera-end program is one).
    pub camera: Option<CameraCue>,
    /// The latest line.
    pub line: Option<CutLine>,
    /// The npc ids that speak a line of the running cutscene (0 = the avatar), in script order,
    /// read from its state chain when it begins (FACE-02-36: the presentation loads their heads
    /// ahead). Empty outside a cutscene, and for a cutscene resumed from a save.
    pub speakers: Vec<u32>,
    /// For each speaker a spawn action of the scripts brings into the world (`CGdsFigureSpawn`
    /// with its npc id): the unit it spawns as, so its head can load before it appears.
    pub speaker_units: Vec<(u32, u16)>,
    /// Script effects by figure slot.
    pub effects: BTreeMap<u16, Vec<FigureEffect>>,
    /// Script effects on non-figure targets (a monument's script id), by that id.
    pub object_effects: BTreeMap<u32, Vec<FigureEffect>>,
    /// Script effects on map positions (`TargetType = World`), by cell.
    pub world_effects: BTreeMap<(u16, u16), Vec<FigureEffect>>,
    pub(crate) events: Vec<CutsceneEvent>,
}

impl Cutscene {
    pub fn active(&self) -> bool {
        self.since.is_some()
    }

    /// Whether a line's speech is playing at `tick`.
    pub fn speech_playing(&self, tick: u64) -> bool {
        self.line.as_ref().is_some_and(|l| tick < l.until)
    }

    /// The line on screen at `tick`, if any.
    pub fn line_at(&self, tick: u64) -> Option<&CutLine> {
        self.line.as_ref().filter(|l| tick < l.until)
    }

    /// Whether figure `slot` carries effect `name` at `tick`.
    pub fn has_effect(&self, slot: u16, name: &str, tick: u64) -> bool {
        self.effects
            .get(&slot)
            .is_some_and(|list| list.iter().any(|e| e.name == name && e.runs(tick)))
    }

    /// Drop effects that ran out or faded out after a stop.
    pub(crate) fn expire(&mut self, tick: u64) {
        let live = |e: &FigureEffect| !e.gone(tick);
        for list in self.effects.values_mut() {
            list.retain(live);
        }
        self.effects.retain(|_, l| !l.is_empty());
        for list in self.object_effects.values_mut() {
            list.retain(live);
        }
        self.object_effects.retain(|_, l| !l.is_empty());
        for list in self.world_effects.values_mut() {
            list.retain(live);
        }
        self.world_effects.retain(|_, l| !l.is_empty());
    }
}

/// How long a cutscene line's speech plays, in ticks (without the tail).
pub trait SpeechClock {
    /// `avatar`: the line is the avatar's (the player-character bank, by the avatar's sex).
    fn ticks(&self, tag: &str, avatar: bool) -> u64;
}

/// A clock that knows no clips: every line is over at once (only the tail plays).
pub struct Silent;

impl SpeechClock for Silent {
    fn ticks(&self, _tag: &str, _avatar: bool) -> u64 {
        0
    }
}

/// The length of an MPEG audio payload in seconds, from its frame headers (no decode).
pub fn mp3_seconds(bytes: &[u8]) -> Option<f64> {
    use sf_audio::mpeg::{frame_length, frame_offset, frame_parameters};
    let mut at = frame_offset(bytes)?;
    let mut samples = 0u64;
    let mut rate = 0u32;
    while let Some(params) = frame_parameters(bytes, at) {
        let Some(len) = frame_length(&params) else {
            break;
        };
        if len == 0 || at.saturating_add(len) > bytes.len() {
            break;
        }
        samples = samples.saturating_add(u64::from(params.samples_per_frame));
        rate = params.sample_rate;
        at += len;
    }
    (rate > 0).then(|| samples as f64 / f64::from(rate))
}

/// Seconds to ticks the way the trace shows it: rounded to the nearest tenth.
pub fn seconds_to_ticks(seconds: f64) -> u64 {
    if seconds.is_finite() && seconds > 0.0 {
        (seconds * 10.0).round() as u64
    } else {
        0
    }
}

/// The speech clock over the install's speech banks: `sound/speech/<tag>.mp3` for NPCs,
/// `sound/speech/{male,female}/<tag>.mp3` for the avatar (the bank rule of `sf_audio::speech`).
pub struct InstallSpeech {
    files: crate::files::ScriptFiles,
    female: bool,
    cache: std::cell::RefCell<BTreeMap<(String, bool), u64>>,
}

impl InstallSpeech {
    pub fn open(install: &std::path::Path, female: bool) -> Result<InstallSpeech, String> {
        Ok(InstallSpeech {
            files: crate::files::ScriptFiles::open(install)?,
            female,
            cache: std::cell::RefCell::new(BTreeMap::new()),
        })
    }
}

impl SpeechClock for InstallSpeech {
    fn ticks(&self, tag: &str, avatar: bool) -> u64 {
        let key = (tag.to_ascii_lowercase(), avatar);
        if let Some(t) = self.cache.borrow().get(&key) {
            return *t;
        }
        let bank = if !avatar {
            ""
        } else if self.female {
            "female/"
        } else {
            "male/"
        };
        let mut paths = vec![format!("sound/speech/{bank}{}.mp3", key.0)];
        if avatar {
            paths.push(format!("sound/speech/{}.mp3", key.0));
        }
        let ticks = paths
            .iter()
            .find_map(|p| self.files.read(p))
            .and_then(|bytes| mp3_seconds(&bytes))
            .map_or(0, seconds_to_ticks);
        self.cache.borrow_mut().insert(key, ticks);
        ticks
    }
}

/// The calls a motion-spline file makes on `Camera` (CUTSCENE-01-06).
const SPLINE_VERBS: &[&str] = &[
    "MotionSpline_Reset",
    "MotionSpline_SetBehaviour",
    "MotionSpline_AddSplinePoint",
    "MotionSpline_SetMovementLength",
    "MotionSpline_SetCorrection",
    "MotionSpline_SetSlowDown",
];

/// A motion-spline file as the text program `sf_script::motion_spline` reads.
///
/// The paks ship these files as compiled Lua 4.0 chunks; the engine runs them against its
/// camera (0x007E76C0). Here the chunk runs in a Lua state of its own whose `Camera` records each
/// call, and the calls are written back out in the file's source form (numbers in full, a point's
/// script as a `[[ ]]` string). A text file is returned as it is.
pub fn spline_program(bytes: &[u8]) -> Result<String, String> {
    use std::cell::RefCell;
    use std::rc::Rc;

    use sf_lua::{State, Table, Value};

    if bytes.first() != Some(&0x1B) {
        return Ok(bytes.iter().map(|&b| char::from(b)).collect());
    }
    let mut st = State::new();
    sf_lua::install(&mut st);
    let out = Rc::new(RefCell::new(String::new()));
    let camera = Rc::new(RefCell::new(Table::new()));
    for verb in SPLINE_VERBS {
        let out = Rc::clone(&out);
        let name = (*verb).to_string();
        let record = crate::runtime::native(verb, move |_, args| {
            // `Camera:Verb(...)` hands the table over first.
            let parts: Vec<String> = args
                .iter()
                .skip(1)
                .map(|a| match a {
                    Value::Number(n) => format!("{n}"),
                    Value::Int(i) => i.to_string(),
                    other => {
                        let text: String = other
                            .to_bytes()
                            .map(|b| b.iter().map(|&c| char::from(c)).collect())
                            .unwrap_or_default();
                        format!("[[{text}]]")
                    }
                })
                .collect();
            out.borrow_mut()
                .push_str(&format!("Camera:{name}( {} )\n", parts.join(" , ")));
            Ok(Vec::new())
        });
        camera
            .borrow_mut()
            .raw_set(Value::str(verb), record)
            .map_err(|e| e.message)?;
    }
    st.set_global("Camera", Value::Table(camera));
    sf_lua::run_bytecode(&mut st, "camera spline", bytes).map_err(|e| e.message)?;
    let text = out.borrow().clone();
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effects_run_out() {
        let mut c = Cutscene::default();
        c.effects.entry(3).or_default().push(FigureEffect {
            number: 1036,
            stopped: None,
            name: "SimpleInvis".into(),
            since: 10,
            until: Some(40),
        });
        assert!(c.has_effect(3, "SimpleInvis", 39));
        assert!(!c.has_effect(3, "SimpleInvis", 40));
        c.expire(40);
        assert!(c.effects.is_empty());
    }

    #[test]
    fn a_stopped_effect_fades_out_and_is_gone() {
        let mut c = Cutscene::default();
        c.world_effects
            .entry((307, 234))
            .or_default()
            .push(FigureEffect {
                name: "BuildingFire".into(),
                number: 1037,
                since: 10,
                until: None,
                stopped: Some(100),
            });
        let first = c.world_effects.get(&(307, 234)).and_then(|l| l.first());
        assert!(first.is_some_and(|e| !e.runs(101)));
        c.expire(129);
        assert_eq!(c.world_effects.len(), 1, "still fading");
        c.expire(130);
        assert!(c.world_effects.is_empty());
    }

    #[test]
    fn ticks_round_to_tenths() {
        assert_eq!(seconds_to_ticks(1.888), 19);
        assert_eq!(seconds_to_ticks(4.109), 41);
        assert_eq!(seconds_to_ticks(-1.0), 0);
    }

    #[test]
    fn garbage_has_no_length() {
        assert_eq!(mp3_seconds(b"not audio"), None);
    }
}
