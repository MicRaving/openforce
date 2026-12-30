// SPDX-License-Identifier: GPL-3.0-or-later
//! The game's sound families on the mixing API: UI samples, work, spells, footsteps and the
//! ambience loops (`docs/spec/SOUND-01.md` SOUND-01-5..-9).

use crate::combat::CueTable;
use crate::ui::UiCue;
use crate::work::WorkCue;
use crate::{CueKind, SoundSystem, Vec3};
use sf_core::error::R;

impl SoundSystem {
    /// Play a UI sample (`CueKind::Ui`: the script's stored name already carries its `.wav`).
    pub fn play_ui(&mut self, cue: UiCue) -> R<crate::VoiceId> {
        self.play_cue(CueKind::Ui, cue.name())
    }

    /// A worker's stroke at its place, from `DrwSound.lua`'s `work_*` table.
    pub fn play_work(
        &mut self,
        table: &CueTable,
        cue: WorkCue,
        position: Vec3,
    ) -> R<Option<crate::VoiceId>> {
        self.play_script_cue(table, cue.cue(), position, false)
    }

    /// A spell's cast or impact cue at its place.
    pub fn play_spell(
        &mut self,
        table: &CueTable,
        cue: &str,
        position: Vec3,
    ) -> R<Option<crate::VoiceId>> {
        self.play_script_cue(table, cue, position, false)
    }

    /// A walking figure's footstep at its place; the cue is [`crate::variety::step_cue`]'s.
    pub fn play_step(
        &mut self,
        table: &CueTable,
        cue: &str,
        position: Vec3,
    ) -> R<Option<crate::VoiceId>> {
        self.play_script_cue(table, cue, position, false)
    }

    /// A looping `DrwSound.lua` ambience cue at the water body or the burning object.
    pub fn play_place_loop(
        &mut self,
        table: &CueTable,
        cue: &str,
        position: Vec3,
    ) -> R<Option<crate::VoiceId>> {
        self.play_script_cue(table, cue, position, true)
    }

    /// An `atmo_*` file from `sound/` played round and round, 2D (an effect's own bed; the rows of
    /// `SndEnvSounds.lua` are [`SoundSystem::play_env_one_shot`]'s).
    pub fn play_env_loop(&mut self, cue: &str) -> R<crate::VoiceId> {
        self.play_cue_looped(CueKind::Environment, cue)
    }

    /// An environment-collection **one-shot**: 2-D with the engine's own gain and pan
    /// (`AIL_set_sample_volume_pan`, `0x00574E90`), not a 3-D position (SOUND-01-9). `pan` is
    /// `-1..1` (the engine's `0..1` recentred).
    pub fn play_env_one_shot(&mut self, cue: &str, gain: f32, pan: f32) -> R<crate::VoiceId> {
        self.play_cue_flat(CueKind::Environment, cue, gain, pan)
    }
}
