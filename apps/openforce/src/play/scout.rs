// SPDX-License-Identifier: GPL-3.0-or-later
//! The enemy's report (AI-01-11, AI-01-16) and the fight it starts (AI-01-16, COMBAT-01-07):
//! the minimap's yellow scout ring and red engagement ring, the lookout cue and the fight music.
//!
//! The player's own sighting stays in `sync.rs` (`sync_alerts`) and keeps a neutral ring so the
//! two signals never double up. This module only reads the sim and sends it commands (a sound
//! cue, a minimap alert); it holds no sim state of its own.

use super::*;
use crate::ingame::PingKind;
use sf_game::ai::{CombatMusic, CombatStatus};
use sf_ui::alert_colour;

/// Yellow ring for a scout that spotted the player (UI-01-54).
const SCOUT_COLOUR: [u8; 3] = alert_colour::SCOUT;
/// Red ring when a fight starts against the player.
const ENGAGE_COLOUR: [u8; 3] = alert_colour::ATTACK;

impl Game {
    /// An enemy scout (the AI's bit 0x40, or an `Activity::Scout` member) has newly perceived a
    /// player-owned figure: ring its cell yellow and play the lookout cue once. The sim's
    /// `ai.sight.scout_seen` list only holds the scout's last look, so a scout that keeps seeing
    /// the player does not repeat.
    pub(super) fn sync_enemy_scouts(&mut self) {
        let player = self.figure(self.hero).map_or(1, |f| f.owner);
        let mut fresh: BTreeSet<u16> = BTreeSet::new();
        for (scout, targets) in self.world.ai.sight.scout_reports() {
            let Some(figure) = self.figure(scout) else {
                continue;
            };
            if figure.owner == player {
                continue;
            }
            if targets
                .iter()
                .any(|t| self.figure(*t).is_some_and(|f| f.owner == player))
            {
                fresh.insert(scout);
            }
        }
        let new_cells: Vec<Cell> = fresh
            .difference(&self.sync.enemy_scouts)
            .filter_map(|s| self.figure(*s).map(|f| f.cell))
            .collect();
        self.sync.enemy_scouts = fresh;
        // The spotted units answer (the ScoutVoices mod, SOUND-01-MODS). The report is the
        // mod's alert signal ("enemy spotted", kind 3); the ring and the lookout cue below are
        // the engine's own display and keep their throttle, so the voice does not depend on a
        // ring that a player's own sighting of the scout may have swallowed.
        self.voice_spotted(&new_cells);
        if new_cells.is_empty() || self.ui.is_none() {
            return;
        }
        // The engine's throttle decides which reports ring and cue (UI-01-85): a report inside
        // an area that rang within the last minute is dropped, sound and ring alike.
        let now = self.sim_tick();
        let mut rang = false;
        if let Some(ui) = self.ui.as_mut() {
            for cell in new_cells {
                rang |= ui.ping(PingKind::Scout, cell, SCOUT_COLOUR, now);
            }
        }
        if rang {
            self.ui_sound(sf_sound::UiCue::EnemySpotted);
        }
    }

    /// A fight has started against the player: ring the contact cell red, play the warning cue and
    /// start the fight music. The contact is an actual engagement (a hate entry above the engaged
    /// aggro, or an AI attack wave launched at the player); a sighting alone carries no hate.
    /// The music follows `SndSetCombatStatus` (AI-01-16) and is kept while any aggro is still
    /// on the map, then cleared.
    pub(super) fn sync_engagement(&mut self) {
        let player = self.figure(self.hero).map_or(1, |f| f.owner);
        let status = self.world.combat_status(player);
        let contact = self
            .world
            .fight_contact(player)
            .or_else(|| self.world.enemy_attack_wave(player));
        let fighting = contact.is_some();
        if fighting && !self.sync.engaged {
            if let Some(contact) = contact {
                // A fight that re-starts in the same area within a minute rings nothing new
                // (UI-01-85), so the cue waits for the throttle too.
                let now = self.sim_tick();
                let rang = match self.ui.as_mut() {
                    Some(ui) => ui.ping(PingKind::Attack, contact.cell, ENGAGE_COLOUR, now),
                    None => true,
                };
                if rang {
                    self.ui_sound(sf_sound::UiCue::Alarm);
                }
            }
        }
        self.sync.engaged = fighting;
        let desired = desired_music(&status, self.sync.combat_music);
        self.sync.combat_music = desired;
    }

    /// The fight music the combat status asks for (the shell applies it through the director).
    pub fn combat_music(&self) -> Option<CombatMusic> {
        self.sync.combat_music
    }
}

fn desired_music(status: &CombatStatus, current: Option<CombatMusic>) -> Option<CombatMusic> {
    // Only the script's thresholds (SndSetCombatStatus 425-472, AI-01-28): a lone non-avatar
    // fight stays silent, and a previous track is kept while the six tables still hold a fight.
    // The round-26 "music on any engagement" deviation let a single sighting-grade contact
    // start the war track (the owner's round-47 finding: "war music starts regularly without a
    // fight"), so it is gone.
    status.music(current)
}
