// SPDX-License-Identifier: GPL-3.0-or-later
//! The enemy's report (AI-01-11, AI-01-16) and the fight it starts (AI-01-16, COMBAT-01-07):
//! the minimap's yellow scout ring and red attack ring, the lookout cue, the attack jingle and the
//! fight music.
//!
//! The player's own sighting stays in `sync.rs` (`sync_alerts`) and keeps a neutral ring so the
//! two signals never double up. This module only reads the sim and sends it commands (a sound
//! cue, a minimap alert); it holds no sim state of its own.

use super::*;
use crate::ingame::PingKind;
use sf_game::ai::{CombatMusic, CombatStatus};
use sf_game::handlers::GameEvent;
use sf_ui::alert_colour;

/// Yellow ring for a scout that spotted the player (UI-01-54).
const SCOUT_COLOUR: [u8; 3] = alert_colour::SCOUT;
/// Red ring where a blow falls on the player's side.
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
        // the engine's own display and keep their throttle, so the voice does not depend on them.
        self.voice_spotted(&new_cells);
        if new_cells.is_empty() || self.ui.is_none() {
            return;
        }
        // The engine's throttle decides which reports ring and cue (UI-01-85, kind 3): a report
        // less than a second after another one or close to it is dropped, sound and ring alike.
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

    /// A blow at the player's own figures or buildings, or at an ally's, rings the minimap red and
    /// plays the attack jingle (`0x009E3B20` -> `0x00A2DF70`, SOUND-01-56). The ping list's
    /// throttle (UI-01-85) keeps it to one a minute in one area, however many blows fall.
    pub(super) fn attack_warning(&mut self, events: &[GameEvent]) {
        let Some(player) = self.figure(self.hero).map(|f| f.owner) else {
            return;
        };
        for event in events {
            let struck = match event {
                GameEvent::BuildingHit { building, .. } => {
                    let record = self.world.rts.records.get(building);
                    record.map(|r| (r.cell, r.owner))
                }
                // A miss (0x19) and every damage below 32000 (5 / 0x1F) arrive as FigureHurt,
                // with the attacker and the victim; a kill by script is silent. A tick of a
                // lasting spell is no hit. The engine never asks whether the victim still lives,
                // so the killing blow warns too (0x006F4A57 posts the hit before the life word
                // moves). No warning for a hunter hit by its own prey (UI-01-347).
                GameEvent::FigureHurt {
                    attacker,
                    figure: target,
                    damage,
                    lasting: false,
                } if *damage < 32_000 => self
                    .figure(*target)
                    .filter(|f| {
                        f.job.task != sf_game::rts::task::HUNTER || f.job.target.index != *attacker
                    })
                    .map(|f| (f.cell, f.owner)),
                _ => None,
            };
            let Some((cell, _)) =
                struck.filter(|(_, owner)| *owner == player || self.allied(player, *owner))
            else {
                continue;
            };
            let now = self.sim_tick();
            let rings = self
                .ui
                .as_mut()
                .is_none_or(|ui| ui.ping(PingKind::Attack, cell, ENGAGE_COLOUR, now));
            if rings {
                self.ui_sound(sf_sound::UiCue::JingleAttack);
            }
        }
    }

    /// Whether two players of a network game are in one team.
    fn allied(&self, player: u16, other: u16) -> bool {
        let Some(session) = self.mp.as_ref() else {
            return false;
        };
        let team = session.alliance(player);
        other != 0 && team != sf_net::proto::CHAT_ALL && team == session.alliance(other)
    }

    /// The fight music follows `SndSetCombatStatus` (AI-01-16) and is kept while any aggro is still
    /// on the map, then cleared.
    pub(super) fn sync_engagement(&mut self) {
        let player = self.figure(self.hero).map_or(1, |f| f.owner);
        let status = self.world.combat_status(player);
        let desired = desired_music(&status, self.sync.combat_music);
        self.sync.combat_music = desired;
    }

    /// The fight music the combat status asks for (the shell applies it through the director).
    pub fn combat_music(&self) -> Option<CombatMusic> {
        self.sync.combat_music
    }

    /// The avatar figure's cell: the `x, y` the engine hands to `SndSetAvatarPosition`
    /// every frame (`0x005BCEA0`, SOUND-01-28) so the music director can pick the location
    /// region the avatar stands in.
    pub fn avatar_cell(&self) -> Option<Cell> {
        self.figure(self.hero).map(|f| f.cell)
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
