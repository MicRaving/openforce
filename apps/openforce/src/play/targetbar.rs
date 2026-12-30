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
    /// The avatar alone is selected: the bottom row shows its whole memory, and the quick
    /// spell bar lists the spells that fit the avatar himself as the target (QUICKSPELL-01-09).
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
impl BarMode {
    /// The relation the quick spell bar filters its columns by (`0x009E3550` hands every
    /// column to the per-target filter `0x00964E83`, also when the one selected figure is
    /// the avatar himself): the bars' target relation, and for the avatar-selected case
    /// the friend relation of the avatar to himself. The bottom row is not filtered: it
    /// shows the selected figure's own page whole. QUICKSPELL-01-09.
    pub fn quick_filter(self) -> BarFilter {
        match self {
            BarMode::Own => BarFilter::Friend,
            BarMode::Target { filter, .. } | BarMode::Object { filter } => filter,
        }
    }
}

pub fn object_filter(hostile: bool) -> BarFilter {
    if hostile {
        BarFilter::Enemy
    } else {
        BarFilter::Friend
    }
}

/// The filter of a selected building's relation (`0x00965071` through `0x006DA2C0`, the
/// figure-building test [`sf_game::World::building_sides`]): a hostile side lists the offensive
/// spells, a friendly or neutral one the helpful spells. A same-clan team-mate's building takes
/// the race relation, not an owner test.
pub fn building_filter(world: &sf_game::World, hero: u16, building: u16) -> BarFilter {
    object_filter(
        world
            .building_sides(hero, building)
            .is_some_and(|(_, hostile)| hostile),
    )
}

/// The filter of a selected monument's relation (`0x00965071` through `0x0069B5E0` kind-3,
/// [`sf_game::World::monument_hostile`]): a stone of another clan is hostile, an ownerless one
/// is no hostile target, the same clan falls to the relation race against race 0.
pub fn monument_filter(world: &sf_game::World, hero: u16, monument: u16) -> BarFilter {
    let hostile = world.figure(hero).is_some_and(|f| {
        world
            .rts
            .monuments
            .get(&monument)
            .is_some_and(|m| world.monument_hostile(f, m))
    });
    object_filter(hostile)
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
    /// hero is the target, the selected avatar shows its whole memory in the bottom row
    /// (the quick bar then filters by the avatar himself, [`BarMode::quick_filter`]),
    /// nothing selected shows nothing, and several selected figures show nothing
    /// (`0x009E3550` builds the lists for a selection of exactly one, UI-01-302).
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
    /// is selected (the engine's target `(kind, id)` relation `0x00965071` through `0x0069B5E0`:
    /// kind 2 reads `0x006DA2C0`, kind 3 the stone's kind-3 arm).
    fn selected_object_filter(&self) -> Option<BarFilter> {
        if let Some(b) = self.rts.building {
            return Some(building_filter(&self.world, self.hero, b));
        }
        if let Some(m) = self.rts.monument {
            return Some(monument_filter(&self.world, self.hero, m));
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

    /// The enemy the bar's attack cells strike: the one selected figure, building or monument of
    /// an enemy.
    pub(super) fn bar_attack_target(&self) -> Option<crate::ingame::AttackTarget> {
        use crate::ingame::AttackTarget;
        match self.selected_bar_mode()? {
            BarMode::Target {
                figure,
                filter: BarFilter::Enemy,
            } => Some(AttackTarget::Figure(figure)),
            BarMode::Object {
                filter: BarFilter::Enemy,
            } => self
                .rts
                .building
                .map(AttackTarget::Building)
                .or_else(|| self.rts.monument.map(AttackTarget::Monument)),
            _ => None,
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
    fn the_quick_bar_filters_by_the_bars_target_avatar_himself_included() {
        // QUICKSPELL-01-09: `0x009E3550` hands every column to the per-target filter
        // `0x00964E83`, also when the one selected figure is the avatar: the quick bar
        // then lists the friend spells (an enemy spell such as the Greyfell start's Pain
        // does not appear under the portraits), while a target/object mode passes its
        // own relation through.
        assert_eq!(BarMode::Own.quick_filter(), BarFilter::Friend);
        assert_eq!(
            BarMode::Target {
                figure: 7,
                filter: BarFilter::Enemy
            }
            .quick_filter(),
            BarFilter::Enemy
        );
        assert_eq!(
            BarMode::Object {
                filter: BarFilter::Friend
            }
            .quick_filter(),
            BarFilter::Friend
        );
    }

    #[test]
    fn an_objects_relation_picks_the_helpful_or_the_offensive_list() {
        // UIG-09: the engine's relation (`0x00965071` -> `0x0069B5E0`; kind 2 through
        // `0x006DA2C0`) decides: a team-mate falls to the race relation, not an owner test.
        use sf_game::battle::{BattleRules, RaceBattle};
        use sf_game::rts::construction::BuildingRecord;
        use sf_game::rts::Monument;
        use sf_game::{Cell, Figure, JobTable, MapGrid, World};
        let row = |faction| RaceBattle {
            faction,
            ..RaceBattle::default()
        };
        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        w.set_battle_rules(BattleRules::from_rows(
            &[(1, row(1)), (6, row(2))],
            &[((1, 1), 100), ((2, 2), 100), ((1, 2), -100), ((2, 1), -100)],
        ));
        w.set_clan(2, 1); // owner 2 is a team-mate of owner 1
        w.insert(
            1,
            Figure {
                owner: 1,
                race: 1,
                cell: Cell::new(10, 10),
                ..Figure::default()
            },
        );
        let building = |owner: u16, race: u8| BuildingRecord {
            owner,
            race,
            cell: Cell::new(20, 20),
            kind: 1,
            health: 100,
            ..BuildingRecord::default()
        };
        w.rts.records.insert(3, building(1, 1));
        w.rts.records.insert(4, building(2, 1));
        w.rts.records.insert(5, building(2, 6));
        w.rts.records.insert(6, building(3, 1));
        w.rts.records.insert(7, building(0, 6));
        assert_eq!(building_filter(&w, 1, 3), BarFilter::Friend, "own");
        assert_eq!(
            building_filter(&w, 1, 4),
            BarFilter::Friend,
            "a team-mate's same-race building is friendly"
        );
        assert_eq!(
            building_filter(&w, 1, 5),
            BarFilter::Enemy,
            "a team-mate's building of a hostile race is an enemy target"
        );
        assert_eq!(building_filter(&w, 1, 6), BarFilter::Enemy, "another clan");
        assert_eq!(
            building_filter(&w, 1, 7),
            BarFilter::Enemy,
            "an ownerless building of a hostile race"
        );
        let stone = |owner: u16| Monument {
            object: 0,
            kind: 0x301,
            cell: Cell::new(30, 30),
            angle: 0,
            owner,
            capacity: 0,
            timer: 0,
            exit: None,
            progress: 0,
            duration: 0,
            power: 60,
            power_max: 60,
            queue: std::collections::VecDeque::new(),
        };
        for (id, owner) in [(11u16, 1u16), (12, 2), (13, 3), (14, 0)] {
            w.rts.monuments.insert(id, stone(owner));
        }
        assert_eq!(monument_filter(&w, 1, 11), BarFilter::Friend, "own stone");
        assert_eq!(
            monument_filter(&w, 1, 12),
            BarFilter::Friend,
            "a team-mate's stone (same clan, race against 0 is friendly)"
        );
        assert_eq!(
            monument_filter(&w, 1, 13),
            BarFilter::Enemy,
            "another clan's stone"
        );
        assert_eq!(
            monument_filter(&w, 1, 14),
            BarFilter::Friend,
            "an ownerless stone is no hostile target (0x0069B5E0 requires a slot owner)"
        );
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
