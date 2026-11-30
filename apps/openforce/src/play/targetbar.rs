// SPDX-License-Identifier: GPL-3.0-or-later
//! The hero's spell bars follow the figure pointed at or selected (QUICKSPELL-01).
//!
//! The manual: "actions and magic spells appear under your avatar and heroes when you select a
//! friendly unit"; a friend lists only the helpful ones, an enemy the offensive ones. The engine
//! builds the bars' action lists per selected target (`CUiMain` QS-sub update `0x009E3550` ->
//! `0x00964E83` / `0x00965071`, which test every spell of the avatar and heroes against the target
//! by its `CastType1`, SPELL-01-01) and clicking a cell casts at that target at once.

use super::*;
use crate::ingame::BarFilter;

/// What the bars show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarMode {
    /// The avatar is selected and nothing else is pointed at: the whole spell memory.
    Own,
    /// Another figure is the target; the bars list the spells that fit it.
    Target { figure: u16, filter: BarFilter },
    /// A building, a monument or a world object is selected: the selection holds no figure, so
    /// the bars list the avatar's spells that fit the object by its relation (the engine's
    /// selection kind 2/3; `0x009E3550` builds the avatar's list for it). No cast target: a
    /// click arms the cast tool rather than casting at the object (the engine casts at the
    /// entry's kind/id; ours has no object cast target yet, QUICKSPELL-01 open).
    Object { filter: BarFilter },
}

/// The action bar's page (`CUiMain`'s byte `+0x7700`, `0x009EE770`): the figure's action/spell
/// page, or the worker page of one selected own building with a worker slot (`0x00966B2D`'s
/// worker-slot query is nonzero, and the four page buttons swap).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarPage {
    Action,
    Worker,
}

/// The relation an object's owner gives the bar: the player's own side lists the helpful spells,
/// every other (including the neutral owner 0) the offensive ones (the step check's relation
/// `0x006FE7B9`).
pub fn object_filter(owner: u16, player: u16) -> BarFilter {
    if owner != 0 && owner == player {
        BarFilter::Friend
    } else {
        BarFilter::Enemy
    }
}

/// The page of a selected building (`0x009EE770`): the worker page for one own, finished
/// building with a worker slot, the action page otherwise.
pub fn building_page(owner: u16, player: u16, complete: bool, max_workers: u8) -> BarPage {
    if owner == player && complete && max_workers > 0 {
        BarPage::Worker
    } else {
        BarPage::Action
    }
}

impl Game {
    /// A figure that can be the bars' target: alive, not the hero.
    fn bar_target_ok(&self, slot: u16) -> bool {
        slot != self.hero
            && self
                .world
                .figure(slot)
                .is_some_and(|f| !f.is_free() && !f.has_flag(sf_game::figure::figure_flags::DEAD))
    }

    /// The filter a target gives: enemy of the hero, or friend.
    fn bar_filter(&self, target: u16) -> Option<BarFilter> {
        let hero = self.figure(self.hero)?;
        let other = self.figure(target)?;
        // The step check's relation (0x006FE7B9): players of different clans, else the factions,
        // each figure read by its relation race (a summoned pet by its master's).
        let hostile = match self.world.battle.as_ref() {
            Some(_) => self.world.enemies(hero, other),
            None => hero.owner != 0 && other.owner != 0 && hero.owner != other.owner,
        };
        Some(if hostile {
            BarFilter::Enemy
        } else {
            BarFilter::Friend
        })
    }

    /// Remember the figure under the pointer while the pointer is in the world; the pointer on the
    /// HUD (on the bar itself) keeps the last one, so a spell can be clicked.
    pub(super) fn update_bar_latch(&mut self) {
        let over_ui = self.ui.as_ref().is_some_and(GameUi::pointer_over_ui);
        if over_ui {
            return;
        }
        self.bar_latch = self.hover.filter(|h| self.bar_target_ok(*h));
    }

    /// What the bars show now: the selection only, never the figure pointed at (r60 owner
    /// finding: the quick spell bar changes only when the selection changes; the earlier
    /// hover-following of round 47 is retired). A single selected figure other than the
    /// hero is the target, the selected avatar shows its whole memory, nothing selected shows
    /// nothing, and several selected figures show nothing (`0x009E3550` builds the lists for a
    /// selection of exactly one, UI-01-302).
    pub fn selected_bar_mode(&self) -> Option<BarMode> {
        if self.selection.len() > 1 {
            return None;
        }
        let selected_other = match self.selection[..] {
            [only] if only != self.hero && self.bar_target_ok(only) => Some(only),
            _ => None,
        };
        match selected_other {
            Some(figure) => Some(BarMode::Target {
                figure,
                filter: self.bar_filter(figure)?,
            }),
            None => {
                // A selected building, monument or world object carries no figure: the bars
                // list the avatar's spells by the object's relation (kind 2/3 of the engine's
                // selection, `0x009E3550`; UIG-09). Only an empty figure selection reaches
                // here: a figure selection clears the RTS selection (`select_many`).
                if self.selection.is_empty() {
                    if let Some(filter) = self.selected_object_filter() {
                        return Some(BarMode::Object { filter });
                    }
                }
                self.hero_selected().then_some(BarMode::Own)
            }
        }
    }

    /// The relation of the selected building, monument or world object to the player, when one
    /// is selected (the engine's target `(kind, id)` relation, `0x006FE7B9`).
    fn selected_object_filter(&self) -> Option<BarFilter> {
        let player = self.player();
        if let Some(b) = self.rts.building {
            let owner = self.world.rts.records.get(&b)?.owner;
            return Some(object_filter(owner, player));
        }
        if let Some(m) = self.rts.monument {
            let owner = self.world.rts.monuments.get(&m)?.owner;
            return Some(object_filter(owner, player));
        }
        // A resource deposit or a portal: neither has an owner, so the relation is the neutral
        // one (hostile).
        self.rts.object.is_some().then_some(BarFilter::Enemy)
    }

    /// The action bar's page for the selection now (`CUiMain` `+0x7700`, `0x009EE770`): one own,
    /// finished building with a worker slot switches the bar to its worker page.
    pub fn bar_page(&self) -> BarPage {
        let Some(b) = self.rts.building else {
            return BarPage::Action;
        };
        let Some(r) = self.world.rts.records.get(&b) else {
            return BarPage::Action;
        };
        building_page(r.owner, self.player(), r.is_complete(), r.max_workers)
    }

    /// The target a click on a bar cell casts at, when the bars are in target mode.
    pub(super) fn bar_cast_target(&self) -> Option<u16> {
        match self.selected_bar_mode()? {
            BarMode::Target { figure, .. } => Some(figure),
            BarMode::Own | BarMode::Object { .. } => None,
        }
    }

    /// Cast `spell` for `caster` at the bars' target now (the bar's cells run the action at the
    /// target, no cast tool in between).
    pub(super) fn cast_from_bar(&mut self, caster: u16, spell: u16, target: u16) {
        let queued = self.held.is(LiveKey::Shift);
        self.queue(sf_game::Command::Cast {
            caster,
            spell,
            target: sf_game::orders::CastTarget::Figure(target),
            queued,
        });
        eprintln!("spellforce: bar casts spell {spell} for {caster} at {target}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_objects_relation_picks_the_helpful_or_the_offensive_list() {
        // UIG-09: the engine's relation (0x006FE7B9) decides; the neutral owner 0 is hostile.
        assert_eq!(object_filter(1, 1), BarFilter::Friend);
        assert_eq!(object_filter(1, 2), BarFilter::Enemy);
        assert_eq!(object_filter(0, 1), BarFilter::Enemy);
    }

    #[test]
    fn a_finished_own_workplace_switches_the_bar_to_its_worker_page() {
        // 0x009EE770: one selected building (kind 3) with a worker slot (+0x00966B2D) sets the
        // page byte +0x7700 to 1. Another owner's or an unfinished building keeps page 0.
        assert_eq!(building_page(1, 1, true, 2), BarPage::Worker);
        assert_eq!(building_page(1, 1, false, 2), BarPage::Action);
        assert_eq!(building_page(1, 1, true, 0), BarPage::Action);
        assert_eq!(building_page(2, 1, true, 2), BarPage::Action);
    }
}
