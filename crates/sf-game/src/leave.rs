// SPDX-License-Identifier: GPL-3.0-or-later
//! The player leaves a map (CAMPAIGN-01-24): before the map is stored, the engine takes
//! everything the player holds off it (0x007270C0). The base falls, the units go, the stones are
//! free again and the player's slot starts over; what a script put under an npc id stays and
//! belongs to nobody. The hero and what the player database keeps cross as a
//! [`PlayerCarry`](crate::PlayerCarry).
//!
//! Callers: every travel to another map (a portal, a bind point, a death whose bind point lies
//! elsewhere) and a player who leaves a LAN game. Saving, loading, quitting and a move inside the
//! map never come here.

use crate::campaign::PlayerCarry;
use crate::figure::{figure_flags, Figure};
use crate::rts::monument::POWER_MAX;
use crate::rts::RtsState;
use crate::world::World;

/// The slot power a freed stone is left with, as the current value and as the maximum
/// (0x006BB570 with its third argument set: 0x00755740 and 0x00755730 with 1).
const FRESH_SLOT_POWER: u16 = 1;

/// What leaves a map with its player.
#[derive(Clone, Debug)]
pub struct Departure {
    /// The hero and the player database's part.
    pub carry: PlayerCarry,
    /// Every figure slot the departure freed, ascending: nothing the map's scripts keyed by one
    /// of them may go into the map's dump.
    pub freed: Vec<u16>,
}

/// The figures and the base of a map as they stood when its player left it, for a view that still
/// shows the map (the portal's camera flight, ours). The world stands still for that view and is
/// dropped after it.
pub struct StandingPicture {
    figures: Vec<(u16, Figure)>,
    rts: RtsState,
}

impl World {
    /// What stands on the map now, without the avatar: it has stepped through the portal.
    pub fn standing_picture(&self, player: u16) -> StandingPicture {
        let avatar = self.avatar_of(player);
        StandingPicture {
            figures: self
                .figures()
                .filter(|(index, _)| avatar != Some(*index))
                .map(|(index, f)| (index, f.clone()))
                .collect(),
            rts: self.rts.clone(),
        }
    }

    /// Put the picture back into a world whose dump is taken. Only for the eye: this world must
    /// not run on.
    pub fn show_again(&mut self, picture: StandingPicture) {
        self.clear_figures();
        for (index, figure) in picture.figures {
            self.insert(index, figure);
        }
        self.rts = picture.rts;
    }

    /// The player leaves this map for another one (0x007270C0). `not_kept` are the living figures
    /// the scripts spawned with `NotPersistant` (figure flag `0x40000000`): those of other owners
    /// go too. The player's own follow the npc id alone, as the engine's loop never looks at the
    /// flag of a figure it has just handed over. `None`, with nothing changed, when the player has
    /// no avatar.
    ///
    /// The engine takes the avatar out after the stones and the buildings. Ours takes it first:
    /// neither step reads it, and a hero that waits inside a stone is then not a production the
    /// stone's reset would cancel.
    pub fn leave_map(&mut self, player: u16, not_kept: &[u16]) -> Option<Departure> {
        let avatar = self.avatar_of(player)?;
        let mut carry = self.take_player_carry(player)?;
        self.forget_figure(avatar);
        // The screen the map was drawn on is closing: no alarm and no sound for what goes now.
        let quiet = (
            self.rts.events.len(),
            self.handlers.events.len(),
            self.heroes.events.len(),
        );
        let mut others: Vec<u16> = not_kept
            .iter()
            .copied()
            .filter(|i| self.figure(*i).is_some_and(|f| f.owner != player))
            .collect();
        let mut freed = self.remove_player_with_avatar(player, Some(avatar));
        others.retain(|i| self.figure(*i).is_some());
        self.drop_figures(&others);
        freed.extend(others);
        freed.push(avatar);
        freed.sort_unstable();
        freed.dedup();
        // The units that died with their stones are losses of this map (0x006F4A57 counts them).
        carry.stats = self.player_stats.get(player).cloned();
        self.rts.events.truncate(quiet.0);
        self.handlers.events.truncate(quiet.1);
        self.heroes.events.truncate(quiet.2);
        Some(Departure { carry, freed })
    }

    /// Everything `player` holds leaves this world (0x007270C0): the stones are reset, the
    /// buildings fall, the figures go, the player's slot starts over. Returns the figure slots
    /// that were freed, ascending.
    ///
    /// A LAN game runs this for a player who left it (0x006284B0); there the avatar is still in
    /// the world and goes with the other figures.
    pub fn remove_player(&mut self, player: u16) -> Vec<u16> {
        if player == 0 {
            return Vec::new();
        }
        // The avatar handle is taken before the stones and the buildings: once it is gone a
        // bare owner-1 figure could fall back as the avatar-shaped figure of `avatar_of`.
        let avatar = self.avatar_of(player);
        self.remove_player_with_avatar(player, avatar)
    }

    fn remove_player_with_avatar(&mut self, player: u16, avatar: Option<u16>) -> Vec<u16> {
        if player == 0 {
            return Vec::new();
        }
        self.free_stones(player);
        self.raze_buildings(player);
        let freed = self.take_player_figures(player, avatar);
        if !self.another_seat(player) {
            self.stop_strategies();
        }
        self.reset_player_slot(player);
        freed
    }

    /// Every monument and bindstone of the player is reset as a released one is (0x006BB6E0), so
    /// the living units the last stone of a place made die and count as lost; the slot then has
    /// the power of a fresh map (0x006BB570).
    fn free_stones(&mut self, player: u16) {
        let mine: Vec<u16> = self
            .rts
            .monuments
            .iter()
            .filter(|(_, m)| m.owner == player)
            .map(|(object, _)| *object)
            .collect();
        for object in mine {
            self.release_monument(player, object);
            if let Some(m) = self.rts.monuments.get_mut(&object) {
                m.power = FRESH_SLOT_POWER;
                m.power_max = FRESH_SLOT_POWER;
            }
        }
        // A rune hero that died with its stone leaves its hero slot.
        self.hero_pass();
    }

    /// Every standing building of the player falls (0x006D8260). One that falls already keeps its
    /// own countdown. No loss is counted: the engine's counter sits in the damage path
    /// (0x006D6D80), which this does not take.
    fn raze_buildings(&mut self, player: u16) {
        let mine: Vec<u16> = self
            .rts
            .records
            .iter()
            .filter(|(id, r)| r.owner == player && !self.rts.falling.contains_key(id))
            .map(|(id, _)| *id)
            .collect();
        for building in mine {
            self.fell_building(building);
            self.rts.selection_sites.remove(&building);
        }
    }

    /// The figure loop: a living figure with an npc id is let go (owner 0, 0x006B6D80); every
    /// other figure of the player, living, dead or waiting, leaves the table.
    fn take_player_figures(&mut self, player: u16, avatar: Option<u16>) -> Vec<u16> {
        let (mut released, mut gone) = (Vec::new(), Vec::new());
        for (index, f) in self.figures() {
            if f.is_free() || f.owner != player {
                continue;
            }
            let living = f.flags & (figure_flags::DEAD | figure_flags::RESERVED_ONLY) == 0;
            if living && f.npc_id != 0 && avatar != Some(index) {
                released.push(index);
            } else {
                gone.push(index);
            }
        }
        for index in released {
            if let Some(f) = self.figure_mut(index) {
                f.owner = 0;
            }
        }
        self.drop_figures(&gone);
        gone
    }

    /// Whether another player still has a seat on this map (the engine looks for an active slot
    /// besides the leaver's): a player with an avatar, or a computer seat.
    fn another_seat(&self, player: u16) -> bool {
        self.ai.computers.seats.keys().any(|o| *o != player)
            || self.figures().any(|(_, f)| {
                !f.is_free()
                    && f.owner != 0
                    && f.owner != player
                    && f.job.task == crate::figure::KIND_AVATAR
            })
    }

    /// The player's slot starts over (0x006A1820): both sides' goods, the healing food, the bank
    /// flags, the production workers, the army level, the hero slots, the upgrades and the
    /// midnight list are empty and the rune power is full. The zeroes are written, not left out:
    /// the dump patches only the slots the world has a value for.
    fn reset_player_slot(&mut self, player: u16) {
        let rts = &mut self.rts;
        *rts.stocks.get_mut(player) = Default::default();
        rts.banks.insert(player, 0);
        rts.production_workers.retain(|(p, _, _), _| *p != player);
        rts.army_level.retain(|(p, _), _| *p != player);
        rts.upgrades.remove(&player);
        rts.midnight.remove(&player);
        rts.power.insert(player, (POWER_MAX, POWER_MAX));
        self.heroes.summoned.retain(|(p, _), _| *p != player);
        let mut food = self.regen_food().clone();
        food.insert(player, [0, 0]);
        self.set_regen_food(food);
        self.respawns.retain(|r| r.player != player);
        self.foreign_bind_points.remove(&player);
        self.claimed_monuments.retain(|m| m.player != player);
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests;
