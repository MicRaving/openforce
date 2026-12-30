// SPDX-License-Identifier: GPL-3.0-or-later
//! The timeline of one cutscene: what a `CreateCutScene` table means when it is drawn as tracks.
//!
//! The tracks are the ones the plan names for the cinematic editor (`docs/EDITOR-PLAN.md` §4.8):
//! the camera, every actor the scene moves, the text and speech lines, the script effects, the UI
//! sounds and - the catch-all - the remaining script events (global flags, quests, spawns).
//!
//! Which track an action lands on is a rule about the action's *subject*:
//!
//! | action | track |
//! |---|---|
//! | `ExecuteCameraScript` | camera; the program it names (CUTSCENE-01-04) |
//! | `CutSceneSay` | text/speech; the speaker is its `NpcId` (CUTSCENE-01-05) |
//! | `SetEffect`, `StopEffect` | effects (CUTSCENE-01-08) |
//! | `PlaySound` | sound (`CGdsUISoundEvent`) |
//! | `Goto`, `LookAtFigure`, `Vanish`, `AttackTarget`, … (an action with an `NpcId`) | that actor |
//! | anything else (`SetGlobalFlagTrue`, `QuestBegin`, `Spawn`, …) | script events |
//!
//! Npc 0 is the player's avatar in every script action (CUTSCENE-01-15: the resolver maps 0 to
//! the player's own figure), so it gets a track named `avatar`.
//!
//! An item's time is its step's key in GD steps (1/10 s): the state machine fires the whole step
//! at once, `(key - previous key) / 10` seconds after the previous one (CUTSCENE-01-01).

use std::collections::BTreeMap;

use super::parse::{Cutscene, Item as ScriptItem, Program};

/// What a track holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TrackKind {
    /// The camera programs the steps run.
    Camera,
    /// One actor, by the npc id the script names (0 is the avatar).
    Actor(u32),
    /// The `CutSceneSay` lines: text and speech.
    Text,
    /// The script effects (`SetEffect`/`StopEffect`).
    Effect,
    /// The UI sounds (`PlaySound`).
    Sound,
    /// Everything else: flags, quests, spawns, reveals.
    Event,
}

impl TrackKind {
    /// The track's row title.
    pub fn label(self) -> String {
        match self {
            TrackKind::Camera => "Camera".to_string(),
            TrackKind::Actor(0) => "avatar (npc 0)".to_string(),
            TrackKind::Actor(npc) => format!("npc {npc}"),
            TrackKind::Text => "Text & speech".to_string(),
            TrackKind::Effect => "Effects".to_string(),
            TrackKind::Sound => "Sound".to_string(),
            TrackKind::Event => "Script events".to_string(),
        }
    }
}

/// One action placed on a track.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// The step the action belongs to (its index in [`Cutscene::steps`]).
    pub step: usize,
    /// The action's index inside the step.
    pub action: usize,
    /// The step's time in GD steps (1/10 s).
    pub time: u32,
    /// The action's name, as the script writes it.
    pub name: String,
    /// The one-line text the row shows.
    pub label: String,
    /// The camera program the item names, when the file defines it.
    pub program: Option<String>,
}

/// One row of the timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub kind: TrackKind,
    pub label: String,
    pub items: Vec<Item>,
}

/// A cutscene as the view draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct Timeline {
    pub name: String,
    /// The scene's length in GD steps: its last key.
    pub last_step: u32,
    /// The scene's length in seconds.
    pub seconds: f64,
    pub tracks: Vec<Track>,
    /// The camera programs the scene's steps name, in step order.
    pub programs: Vec<Program>,
}

impl Timeline {
    /// The track and item a `(step, action)` belongs to, for restoring a selection after the
    /// file was re-read.
    pub fn find(&self, step: usize, action: usize) -> Option<(usize, usize)> {
        self.tracks.iter().enumerate().find_map(|(track, row)| {
            row.items
                .iter()
                .position(|item| item.step == step && item.action == action)
                .map(|item| (track, item))
        })
    }
}

/// Read a cutscene into tracks, resolving the camera programs its steps name.
pub fn build(cutscene: &Cutscene, programs: &BTreeMap<String, Program>) -> Timeline {
    let mut tracks: BTreeMap<TrackKind, Track> = BTreeMap::new();
    let mut used: Vec<String> = Vec::new();
    for (step_index, step) in cutscene.steps.iter().enumerate() {
        for (action_index, item) in step.items.iter().enumerate() {
            let kind = track_of(item);
            let (label, program) = label_of(item, programs);
            if let Some(name) = &program {
                if !used.contains(name) {
                    used.push(name.clone());
                }
            }
            let track = tracks.entry(kind).or_insert_with(|| Track {
                kind,
                label: kind.label(),
                items: Vec::new(),
            });
            track.items.push(Item {
                step: step_index,
                action: action_index,
                time: step.key,
                name: item.name.clone(),
                label,
                program,
            });
        }
    }
    let mut tracks: Vec<Track> = tracks.into_values().collect();
    for track in &mut tracks {
        track
            .items
            .sort_by_key(|item| (item.time, item.step, item.action));
    }
    Timeline {
        name: cutscene.name.clone(),
        last_step: cutscene.last_step(),
        seconds: cutscene.seconds(),
        tracks,
        programs: used
            .iter()
            .filter_map(|name| programs.get(name).cloned())
            .collect(),
    }
}

/// The track an action belongs to (see the table in the module docs).
fn track_of(item: &ScriptItem) -> TrackKind {
    let name = item.name.to_ascii_lowercase();
    match name.as_str() {
        "executecamerascript" => return TrackKind::Camera,
        "cutscenesay" => return TrackKind::Text,
        "seteffect" | "stopeffect" => return TrackKind::Effect,
        "playsound" => return TrackKind::Sound,
        _ => {}
    }
    match actor_of(item) {
        Some(npc) => TrackKind::Actor(npc),
        None => TrackKind::Event,
    }
}

/// The npc an action acts on, when it names one.
///
/// An action that spells `NpcId` acts on that figure; `LookAtFigure{NpcId, Target}` turns the
/// *source* figure (`NpcId`) toward `Target` (CUTSCENE-01-08), and `TeleportAvatar` acts on the
/// avatar. Npc 0 is the avatar anywhere in a script action (CUTSCENE-01-15).
fn actor_of(item: &ScriptItem) -> Option<u32> {
    if item.name.eq_ignore_ascii_case("TeleportAvatar") {
        return Some(0);
    }
    item.number("NpcId").map(|npc| npc.max(0.0) as u32)
}

/// The row text and the camera program of an action.
fn label_of(item: &ScriptItem, programs: &BTreeMap<String, Program>) -> (String, Option<String>) {
    if item.name.eq_ignore_ascii_case("ExecuteCameraScript") {
        return match item.word("Script") {
            Some(program) => {
                let window = programs.get(program).map(|program| {
                    if program.flights.is_empty() {
                        format!("{:.1} s", program.duration())
                    } else {
                        format!(
                            "{:.1} s, {} flight{}",
                            program.duration(),
                            program.flights.len(),
                            crate::ui::widgets::plural_suffix(program.flights.len())
                        )
                    }
                });
                (
                    match window {
                        Some(window) => format!("{program} ({window})"),
                        None => format!("{program} (not defined here)"),
                    },
                    programs.contains_key(program).then(|| program.to_string()),
                )
            }
            None => ("camera program".to_string(), None),
        };
    }
    if item.name.eq_ignore_ascii_case("CutSceneSay") {
        let speaker = item
            .number("NpcId")
            .map(|npc| format!("npc {}", npc.max(0.0) as u32))
            .unwrap_or_else(|| "npc ?".to_string());
        let text = match item.text("Tag") {
            Some(tag) if !tag.is_empty() => tag.to_string(),
            _ => item.text("String").unwrap_or("").to_string(),
        };
        return (format!("{speaker}: {text}"), None);
    }
    if item.name.eq_ignore_ascii_case("SetEffect") || item.name.eq_ignore_ascii_case("StopEffect") {
        let effect = item.text("Effect").unwrap_or("");
        let on_npc = item
            .number("NpcId")
            .map(|npc| format!(" on npc {}", npc.max(0.0) as u32))
            .unwrap_or_default();
        return if item.name.eq_ignore_ascii_case("StopEffect") {
            (format!("stop{on_npc}"), None)
        } else {
            (format!("{effect}{on_npc}"), None)
        };
    }
    if item.name.eq_ignore_ascii_case("PlaySound") {
        return (
            item.text("Sound")
                .map(str::to_string)
                .unwrap_or_else(|| "sound".to_string()),
            None,
        );
    }
    if item.name.eq_ignore_ascii_case("Goto") {
        let x = item.number("X").unwrap_or(0.0);
        let y = item.number("Y").unwrap_or(0.0);
        let mode = item.word("WalkMode").unwrap_or("Walk");
        return (format!("goto ({x:.0}, {y:.0}) {mode}"), None);
    }
    if item.name.eq_ignore_ascii_case("LookAtFigure") {
        let target = item.number("Target").unwrap_or(0.0);
        return (format!("look at npc {}", target.max(0.0) as u32), None);
    }
    if item.name.eq_ignore_ascii_case("LookAtDirection") {
        let direction = item
            .word("Direction")
            .map(str::to_string)
            .unwrap_or_else(|| "?".to_string());
        return (format!("look {direction}"), None);
    }
    // The remaining actions are named by their own first argument when they have one, so a
    // `SetGlobalFlagTrue{Name = "BotenSpawnFlag"}` reads as the flag it sets.
    let detail = item
        .args
        .iter()
        .find_map(|arg| arg.value.text().or_else(|| arg.value.word()))
        .map(|text| format!(" {}", shorten(text, 28)))
        .unwrap_or_default();
    (format!("{}{detail}", item.name), None)
}

/// A text shortened for a row, cut at a character boundary.
fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_string()
    } else {
        let cut: String = text.chars().take(limit.saturating_sub(1)).collect();
        format!("{cut}…")
    }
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
    use crate::cinematic::parse::{cutscenes, programs};

    const SCRIPT: &str = r#"CamA =
[[
  	Camera:ScriptReset()
  	Camera:ScriptAddSpline(0,34,1,"script\\p63\\n0_CameraA.lua")
   	Camera:ScriptStart()
]]

CreateCutScene
{
	Name = "Test",
	BeginConditions = {},
	BeginActions = { SetNoFightFlagTrue {NpcId = 0} },
	TimedActions =
	{
		[0] = {},
		[20] =
		{
			ExecuteCameraScript{Script = CamA},
			CutSceneSay {Tag = "cutrohenGrf001", NpcId = 3107, String = "Willkommen"},
		},
		[30] =
		{
			Goto {X = 69, Y = 265, NpcId = 0, WalkMode = Walk},
			SetEffect {Effect = "DeMaterialize", NpcId = 3107, Length = 5000},
			PlaySound {Sound = "SoundDragonSpawn"},
			SetGlobalFlagTrue {Name = "BotenSpawnFlag"},
		},
		[40] =
		{
			LookAtFigure{NpcId = 3107, Target = 0},
		},
	},
}
"#;

    fn timeline() -> Timeline {
        let scene = cutscenes(SCRIPT.as_bytes())
            .into_iter()
            .next()
            .expect("the scene");
        let cam = programs(SCRIPT.as_bytes());
        build(&scene, &cam)
    }

    #[test]
    fn every_action_lands_on_its_own_track_at_its_step_time() {
        let timeline = timeline();
        assert_eq!(timeline.name, "Test");
        assert_eq!(timeline.last_step, 40);
        assert!((timeline.seconds - 4.0).abs() < 1e-9);
        let kinds: Vec<TrackKind> = timeline.tracks.iter().map(|track| track.kind).collect();
        assert_eq!(
            kinds,
            vec![
                TrackKind::Camera,
                TrackKind::Actor(0),
                TrackKind::Actor(3107),
                TrackKind::Text,
                TrackKind::Effect,
                TrackKind::Sound,
                TrackKind::Event,
            ]
        );
        let camera = timeline.tracks.first().expect("the camera track");
        assert_eq!(camera.label, "Camera");
        let item = camera.items.first().expect("the flight");
        assert_eq!(item.time, 20);
        assert_eq!(item.program.as_deref(), Some("CamA"));
        assert!(item.label.starts_with("CamA (34.0 s"));
        let text = timeline
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Text)
            .expect("the text track");
        assert_eq!(text.items.len(), 1);
        assert_eq!(text.items[0].label, "npc 3107: cutrohenGrf001");
        let avatar = timeline
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Actor(0))
            .expect("the avatar");
        assert_eq!(avatar.label, "avatar (npc 0)");
        assert_eq!(avatar.items.len(), 1);
        assert_eq!(avatar.items[0].label, "goto (69, 265) Walk");
    }

    #[test]
    fn a_selection_survives_the_rebuild() {
        let timeline = timeline();
        // The `LookAtFigure` of step 3 is the last item of npc 3107's track.
        let (track, item) = timeline.find(3, 0).expect("the look");
        let row = timeline.tracks.get(track).expect("the track");
        assert_eq!(row.kind, TrackKind::Actor(3107));
        let placed = row.items.get(item).expect("the item");
        assert_eq!(placed.label, "look at npc 0");
        assert!(timeline.find(9, 9).is_none());
    }

    #[test]
    fn text_of_a_row_is_shortened_at_a_character_boundary() {
        assert_eq!(shorten("abc", 5), "abc");
        assert_eq!(shorten("abcdef", 5), "abcd…");
        assert_eq!(shorten("üüüüüü", 3), "üü…");
    }
}
