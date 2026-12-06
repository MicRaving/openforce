// SPDX-License-Identifier: GPL-3.0-or-later
//! What a script machine may ask of the game.
//!
//! The GDS state machine is a pure data structure; only two kinds of step touch the world:
//! a condition that asks the engine a question (`FigureIsAlive`, `FigureIsInRangeToEntity`,
//! and every class this crate does not model itself), and an action that changes it
//! (`FigureVanish`, `CameraTrackPlay`, ...). This trait is that boundary, so the crate depends
//! on no game crate and a test can observe every call.
//!
//! The typed methods are the documented rules of `SF2-SCRIPT.md`; each one's default forwards
//! to [`ScriptWorld::action`] with the engine class name, so a host that implements only the
//! catch-all still records (and can replay) everything the machines did. Override the ones the
//! game implements for real.

use crate::arg::{call_text, Arg};

/// A camera-track command (`SF2-SCRIPT-CMD-CAMERATRACKPLAY`, `-CLEAR`, `-CAMERATAKEADDTOTRACK`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Camera {
    /// `CameraTrackPlay`: start playing the takes added since the last clear.
    Play,
    /// `CameraTrackClear`: empty the pending track list.
    Clear,
    /// `CameraTakeAddToTrack`: append one take.
    AddTake,
}

/// The world a machine runs against. Every method is a fact the engine owns; nothing here
/// reads the script state.
pub trait ScriptWorld {
    /// The game clock in GD steps for the step about to run, when the world owns one. A world
    /// with a clock puts every timer and time stamp on it (`SF2-SCRIPT-WORLD`); `None` leaves the
    /// script main counting its own steps from 0, which is what [`RecordingWorld`] does.
    fn clock(&mut self) -> Option<u64> {
        None
    }

    /// Called once at the end of every script step, after the last machine ran. A world that owns
    /// a simulation ticks it here, so a driver that only calls [`crate::ScriptMain::step`] (the
    /// trace diff) advances both halves together (`SF2-SCRIPT-WORLD`).
    fn end_step(&mut self) {}

    /// Does any entity carry `tag`? A tag may resolve to more than one entity
    /// (`SF2-SCRIPT-CMD-FIGUREISDEAD`).
    fn figure_exists(&mut self, tag: &str) -> bool;

    /// Is any entity carrying `tag` alive? Dead, vanished and never spawned all read as
    /// "not alive" (`SF2-SCRIPT-CMD-FIGUREISDEAD`).
    fn figure_alive(&mut self, tag: &str) -> bool {
        self.figure_exists(tag)
    }

    /// The position of the first entity carrying `tag`, when the world knows one.
    fn figure_position(&mut self, tag: &str) -> Option<(f64, f64)> {
        let _ = tag;
        None
    }

    /// Every entity carrying `tag`, with its position: an entity tag is not unique
    /// (`SF2-SCRIPT-CMD-FIGUREISDEAD`), and a range condition walks them all
    /// (`SF2-SCRIPT-CMD-FIGUREISINRANGETOENTITY`).
    fn figures_with_tag(&mut self, tag: &str) -> Vec<(f64, f64)> {
        self.figure_position(tag).into_iter().collect()
    }

    /// Is `player` a player of this map? GDS passes `""` for the map scope, so an empty name
    /// is always known (`SF2-SCRIPT-VARS`).
    fn player_exists(&mut self, player: &str) -> bool {
        let _ = player;
        false
    }

    /// A condition class this crate does not model: the world answers it. False is the
    /// honest answer for a world that does not know the question.
    fn condition(&mut self, class: &str, args: &[Arg]) -> bool {
        let _ = (class, args);
        false
    }

    /// An action class this crate does not model: the world performs it.
    fn action(&mut self, class: &str, args: &[Arg]) {
        let _ = (class, args);
    }

    /// Spawn `class` (a `CScriptActionSpawn*` variant) with its constructor arguments.
    /// `spawn_effect` is false when GDS wrapped the action in `NoSpawnEffect{}`, whose
    /// `SpawnEffectDisable` the engine member sets (`GdsActionConditionSystem`).
    fn spawn(&mut self, class: &str, args: &[Arg], spawn_effect: bool) {
        let _ = spawn_effect;
        self.action(class, args);
    }

    /// `FigureVanish`: the figure counts as dead from now on
    /// (`SF2-SCRIPT-CMD-FIGUREVANISH`).
    fn vanish(&mut self, tag: &str) {
        self.action("CScriptActionFigureVanish", &[Arg::str(tag)]);
    }

    /// `AvatarGoldGive` / `AvatarSilverGive` (`CScriptActionPlayerAddMoney`).
    fn give_money(&mut self, player: &str, amount: i32) {
        self.action(
            "CScriptActionPlayerAddMoney",
            &[Arg::str(player), Arg::Int(amount)],
        );
    }

    /// `DialogBegin` (`CScriptActionRequestDialogBegin`): ask the dialog system to open the
    /// player's conversation with `tag` (`DialogBegin{Player, Tag}`,
    /// `GdsActionsDialog.lua`; the exe's constructor is (string, string), `src: 0x00CFCFF8 [rtti]`).
    fn begin_dialog(&mut self, player: &str, tag: &str) {
        self.action(
            "CScriptActionRequestDialogBegin",
            &[Arg::str(player), Arg::str(tag)],
        );
    }

    /// A camera-track command.
    fn camera(&mut self, what: Camera, camera_class: &str, args: &[Arg]) {
        let _ = what;
        self.action(camera_class, args);
    }

    /// The clip length of a `CutsceneSay` line in seconds, which times
    /// `CutsceneSayIsDone` (`SF2-SCRIPT-CMD-CUTSCENESAYTIME`). `None`: this world does not time
    /// lines (the recording world; the caller reports the end with
    /// [`crate::ScriptMain::notify_say_finished`]).
    fn speech_seconds(&mut self, text_tag: &str, speaker: &str) -> Option<f32> {
        let _ = (text_tag, speaker);
        None
    }

    /// `CutsceneSay`: start a speech line. Completion is observed later through
    /// `CutsceneSayIsDone` (`SF2-SCRIPT-CMD-CUTSCENESAY`). `text` is the line's text (the outcry
    /// system resolves it from the tag; empty when the script passed only its tag) and `tail` the
    /// class's unnamed numeric argument (the outcry form's `2147483647`).
    fn cutscene_say(&mut self, text_tag: &str, speaker: &str, text: &str, tail: i32) {
        self.action(
            "CScriptActionCutSceneSay",
            &[
                Arg::str(text_tag),
                Arg::str(speaker),
                Arg::str(text),
                Arg::Int(tail),
            ],
        );
    }
}

/// A world that changes nothing and remembers every call, in order.
///
/// `all_alive` makes `figure_exists`/`figure_alive` true for every tag, which is the state
/// the acceptance run describes ("all figures alive and nothing happening"). Positions stay
/// unknown, so a range condition reads false rather than inventing a coordinate.
#[derive(Default, Clone)]
pub struct RecordingWorld {
    calls: Vec<String>,
    pub all_alive: bool,
    pub players: Vec<String>,
}

impl RecordingWorld {
    pub fn new(all_alive: bool) -> RecordingWorld {
        RecordingWorld {
            calls: Vec::new(),
            all_alive,
            players: Vec::new(),
        }
    }

    pub fn calls(&self) -> &[String] {
        &self.calls
    }

    pub fn take_calls(&mut self) -> Vec<String> {
        std::mem::take(&mut self.calls)
    }

    pub fn record(&mut self, text: String) {
        self.calls.push(text);
    }
}

impl ScriptWorld for RecordingWorld {
    fn figure_exists(&mut self, tag: &str) -> bool {
        self.record(format!("figure_exists({tag:?})"));
        self.all_alive
    }

    fn figure_alive(&mut self, tag: &str) -> bool {
        self.record(format!("figure_alive({tag:?})"));
        self.all_alive
    }

    fn figure_position(&mut self, tag: &str) -> Option<(f64, f64)> {
        self.record(format!("figure_position({tag:?})"));
        None
    }

    fn figures_with_tag(&mut self, tag: &str) -> Vec<(f64, f64)> {
        self.record(format!("figures_with_tag({tag:?})"));
        Vec::new()
    }

    fn player_exists(&mut self, player: &str) -> bool {
        self.record(format!("player_exists({player:?})"));
        self.players.iter().any(|p| p == player)
    }

    fn condition(&mut self, class: &str, args: &[Arg]) -> bool {
        self.record(format!("condition {}", call_text(class, args)));
        false
    }

    fn action(&mut self, class: &str, args: &[Arg]) {
        self.record(format!("action {}", call_text(class, args)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recording_world_remembers_every_call_in_order() {
        let mut world = RecordingWorld::new(true);
        assert!(world.figure_alive("pl_HumanAvatar"));
        world.vanish("npc_1");
        world.give_money("default", 50);
        assert_eq!(
            world.calls(),
            [
                "figure_alive(\"pl_HumanAvatar\")".to_string(),
                "action CScriptActionFigureVanish(\"npc_1\")".to_string(),
                "action CScriptActionPlayerAddMoney(\"default\", 50)".to_string(),
            ]
        );
    }

    #[test]
    fn the_recording_world_has_no_clock_so_the_main_counts_its_own_steps() {
        let mut world = RecordingWorld::new(true);
        assert_eq!(world.clock(), None);
        let mut main = crate::runtime::ScriptMain::new(1);
        main.step(&mut world);
        main.step(&mut world);
        assert_eq!(main.now, 2);
    }

    #[test]
    fn positions_are_unknown_until_a_world_supplies_them() {
        let mut world = RecordingWorld::new(true);
        assert_eq!(world.figure_position("x"), None);
        assert!(world.figures_with_tag("x").is_empty());
    }
}
