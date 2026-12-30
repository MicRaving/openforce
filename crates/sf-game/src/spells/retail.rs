// SPDX-License-Identifier: GPL-3.0-or-later
//! Taking over the spells and effects that were running when the **original** wrote a save
//! (SAVE-01-T60). `sf-gamesave` decodes the engine's chunks into a [`Running`]; this puts it into
//! the world and ends what this build cannot run.

use std::collections::BTreeMap;

use super::{
    actions, handler_kind, key, slot_flags, spell_job, BuildingHit, Delivery, Kind, SpellSlot,
    SHIELDED, SPELL_CAPACITY,
};
use crate::effects::VisualEffect;
use crate::figure::figure_flags;
use crate::monument_bullet::Shot;
use crate::world::World;

/// The slot keys that hold the amount of an attribute change (undone by it at the spell's end).
const CHANGE_KEYS: [u8; 4] = [
    key::STAT_MODIFIER,
    key::STAT_MODIFIER_2,
    key::STAT_MODIFIER_3,
    key::STAT_MODIFIER_4,
];

/// The spells and effects of a save of the original, in this build's terms.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Running {
    /// The highest slot index the table ever used (the header of chunk `0x17`).
    pub max_used: u16,
    pub slots: BTreeMap<u16, SpellSlot>,
    /// Each figure's slots, oldest first.
    pub lists: BTreeMap<u16, Vec<u16>>,
    /// The figures each chain has reached, by slot.
    pub chains: BTreeMap<u16, Vec<u16>>,
    pub deliveries: Vec<Delivery>,
    pub building_hits: Vec<BuildingHit>,
    pub shots: Vec<Shot>,
    /// The effect records by the engine's own index, which is their number here.
    pub effects: BTreeMap<u32, VisualEffect>,
    /// The highest record index the engine ever used (the header of chunk `0x0F`).
    pub last_effect: u32,
    /// The action slots of the unit figures (chunk `0x10` v27, record `+182`; SPELL-01-07,
    /// SAVE-01-T62): the spells each memorised and the recast stamps of a cast.
    pub actions: BTreeMap<u16, [actions::FigureAction; actions::SLOTS]>,
    /// The figures whose record's raise mark (byte `505` bit 2, 0x006B6950) is set: the corpses a
    /// Raise Dead used and the undead it raised (`SpellTable::raised`, SPELL-01-07).
    pub raised: std::collections::BTreeSet<u16>,
}

impl Running {
    /// Bring the state into the form the world's tables hold it in, so that [`Running::is_in`]
    /// compares like with like: a slot index outside the table goes, a list and a chain name only
    /// slots that are there, and the counters are not below what is held.
    pub fn normalise(&mut self) {
        self.slots.retain(|i, _| (1..=SPELL_CAPACITY).contains(i));
        for (index, slot) in &mut self.slots {
            slot.index = *index;
            // Where this build keeps the number of the one record a slot shows, the engine only
            // walks the slot's effect list; the record is the open-ended one of that list.
            let keeps_glow = matches!(
                handler_kind(slot.job),
                Some(
                    Kind::Invisibility
                        | Kind::Conservation
                        | Kind::Control(_)
                        | Kind::Illusion { .. }
                )
            );
            if keeps_glow && slot.get(key::EFFECT_INDEX) == 0 {
                let glow = self
                    .effects
                    .iter()
                    .find(|(_, e)| e.slot == *index && e.length == 0)
                    .map(|(number, _)| *number);
                if let Some(number) = glow {
                    slot.xdata.insert(key::EFFECT_INDEX, number);
                }
            }
        }
        let slots = &self.slots;
        for list in self.lists.values_mut() {
            list.retain(|s| slots.contains_key(s));
        }
        self.lists.retain(|_, list| !list.is_empty());
        self.chains.retain(|s, _| slots.contains_key(s));
        self.max_used = self
            .max_used
            .min(SPELL_CAPACITY)
            .max(self.slots.keys().next_back().copied().unwrap_or(0));
        self.last_effect = self
            .last_effect
            .max(self.effects.keys().next_back().copied().unwrap_or(0));
    }

    /// Whether the world still holds exactly this and nothing the engine's chunks do not say (a
    /// raised corpse, a cooldown): the save the world came from then already carries it.
    pub fn is_in(&self, world: &World) -> bool {
        let table = &world.handlers.spell_table;
        // The unit figures' bars and cooldowns are the ones their action slots gave; a cast since
        // or a changed bar is state the extras image has to carry.
        let books = world
            .figures()
            .filter(|(_, f)| actions::holds_unit_actions(f))
            .all(|(figure, _)| {
                let expected = self
                    .actions
                    .get(&figure)
                    .map(|slots| actions::book_and_recasts(slots).0)
                    .unwrap_or_default();
                world.spellbook(figure) == expected.as_slice()
            });
        books
            && world.handlers.recasts == actions::recasts_from_actions(&self.actions)
            && table.raised == self.raised
            && table.max_used() == self.max_used
            && table.iter().eq(self.slots.iter().map(|(i, s)| (*i, s)))
            && table
                .figure_lists()
                .eq(self.lists.iter().map(|(f, l)| (*f, l.as_slice())))
            && table.chains == self.chains
            && table.deliveries == self.deliveries
            && table.building_hits == self.building_hits
            && world.monument_shots == self.shots
            && world.visual_effects.last_number() == self.last_effect
            && world
                .visual_effects
                .iter()
                .eq(self.effects.iter().map(|(k, e)| (*k, e)))
    }
}

impl World {
    /// Put the running spells and effects of a save of the original into the world. The figures,
    /// the buildings and the spell rows must be in. A spell this build does not run is ended here
    /// ([`World::end_unknown_spell`]); the answer is one line for each of those.
    pub fn take_over_running(&mut self, mut running: Running) -> Vec<String> {
        running.normalise();
        let Running {
            max_used,
            slots,
            lists,
            chains,
            deliveries,
            building_hits,
            shots,
            effects,
            last_effect,
            actions,
            raised,
        } = running;
        // A world without GameData knows one spell (`SpellCatalog::builtin`): it cannot tell a
        // spell it does not run from one whose row it was never given, so it ends none.
        let judges = self.handlers.spells.rows().nth(1).is_some();
        let unknown: Vec<u16> = slots
            .iter()
            .filter(|(_, s)| judges && !self.runs_spell(s))
            .map(|(i, _)| *i)
            .collect();
        let table = &mut self.handlers.spell_table;
        table.restore_slots(
            max_used,
            slots.into_iter().collect(),
            lists.into_iter().collect(),
        );
        table.chains = chains;
        table.deliveries = deliveries;
        table.building_hits = building_hits;
        self.monument_shots = shots;
        self.visual_effects
            .restore(effects.into_iter().collect(), last_effect);
        for (figure, slots) in actions {
            self.adopt_action_slots(figure, &slots);
        }
        // The raise mark of the record (byte 505 bit 2) and the spell table's set agree:
        // `SpellTable::raised` is what a Raise Dead tests and writes, the record carries it out.
        for (figure, f) in self.figures_mut_indexed() {
            f.raised = raised.contains(&figure);
        }
        self.handlers.spell_table.raised = raised;
        unknown
            .into_iter()
            .filter_map(|index| self.end_unknown_spell(index))
            .collect()
    }

    /// Whether this build runs the spell of `slot`: its row is known, its job is the one the line
    /// has (SPELL-01-09), and the job has a handler.
    fn runs_spell(&self, slot: &SpellSlot) -> bool {
        self.handlers.spells.row(slot.spell).is_some()
            && slot.job == spell_job(slot.line)
            && handler_kind(slot.job).is_some()
    }

    /// End a spell this build does not run as the engine ends any spell: the end arm of its job
    /// when that is known (0x0074B0A0), then the hold and the marks the slot's own flag bits stand
    /// for (0x0072A5A0: a figure stays held only while another slot holds it), then Done
    /// (0x0072A730). Answers the line for the load report.
    fn end_unknown_spell(&mut self, index: u16) -> Option<String> {
        let slot = self.handlers.spell_table.get(index)?.clone();
        // An attribute change can only be taken back with the row that says which it was.
        let stuck = self.handlers.spells.row(slot.spell).is_none()
            && CHANGE_KEYS.iter().any(|k| slot.get(*k) != 0);
        self.end_spell(index);
        for holder in self.handlers.spell_table.holders(index) {
            for (bit, flag) in [
                (slot_flags::UNFREEZE, figure_flags::FREEZED),
                (slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE, SHIELDED),
            ] {
                if slot.flags & bit != 0 {
                    self.release_hold_on_corpse(holder, index, bit, flag);
                }
            }
        }
        self.spell_done(index);
        let figure = slot
            .target
            .figure_index()
            .map_or_else(String::new, |f| format!(" on figure {f}"));
        let left = if stuck {
            "; the change it made to the figure's values could not be taken back"
        } else {
            ""
        };
        Some(format!(
            "spell {} (line {}){figure} is unknown to this build and was ended{left}",
            slot.spell, slot.line
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::super::{SpellRow, SpellTarget};
    use super::*;
    use crate::effects::EffectAt;
    use crate::figure::Cell;
    use crate::job::JobTable;
    use crate::map::MapGrid;

    fn world() -> World {
        let mut w = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));

        // A second row: the world has a catalogue and judges what it runs.
        w.handlers.spells.insert_row(SpellRow {
            id: 40,
            line: 22,
            ..SpellRow::default()
        });
        for index in [1, 2] {
            w.insert(
                index,
                crate::figure::Figure {
                    owner: 1,
                    cell: Cell::new(10 + index, 10),
                    ..crate::figure::Figure::default()
                },
            );
        }
        w
    }

    fn held(spell: u16, line: u16) -> SpellSlot {
        SpellSlot {
            to_do: 30,
            spell,
            line,
            job: spell_job(line),
            source: SpellTarget::figure(1),
            target: SpellTarget::figure(2),
            flags: slot_flags::UNFREEZE,
            ..SpellSlot::default()
        }
    }

    #[test]
    fn a_known_spell_goes_on_and_an_unknown_one_lets_its_figure_go() {
        let mut w = world();
        w.figure_mut(2).unwrap().flags |= figure_flags::FREEZED;
        let running = Running {
            max_used: 9,
            slots: BTreeMap::from([(3, held(40, 22)), (5, held(9999, 22))]),
            lists: BTreeMap::from([(2, vec![3, 5, 7])]),
            ..Running::default()
        };
        let lines = w.take_over_running(running);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("9999"));
        assert_eq!(w.handlers.spell_table.max_used(), 9);
        assert_eq!(w.handlers.spell_table.on_figure(2), &[3]);
        assert_eq!(w.handlers.spell_table.get(3).unwrap().to_do, 30);
        assert!(
            w.figure(2).unwrap().has_flag(figure_flags::FREEZED),
            "the known spell still holds it"
        );

        let mut w = world();
        w.figure_mut(2).unwrap().flags |= figure_flags::FREEZED;
        w.take_over_running(Running {
            slots: BTreeMap::from([(5, held(9999, 22))]),
            lists: BTreeMap::from([(2, vec![5])]),
            ..Running::default()
        });
        assert!(w.handlers.spell_table.is_empty());
        assert!(!w.figure(2).unwrap().has_flag(figure_flags::FREEZED));
    }

    #[test]
    fn a_state_taken_over_is_in_the_world_until_something_changes() {
        let mut w = world();
        let mut running = Running {
            max_used: 4,
            slots: BTreeMap::from([(3, held(40, 22)), (2000, held(40, 22))]),
            lists: BTreeMap::from([(2, vec![3, 2000])]),
            effects: BTreeMap::from([(
                6,
                VisualEffect {
                    kind: 3,
                    line: 22,
                    spell: 40,
                    slot: 3,
                    source: EffectAt::Figure(1),
                    target: EffectAt::Figure(2),
                    start: 0,
                    length: 0,
                    stopped: None,
                },
            )]),
            last_effect: 11,
            ..Running::default()
        };
        assert!(w.take_over_running(running.clone()).is_empty());
        running.normalise();
        assert_eq!(running.slots.len(), 1, "a slot past the table is refused");
        assert!(running.is_in(&w));
        w.spell_done(3);
        assert!(!running.is_in(&w));
    }

    /// A unit figure's action slots become its spell bar and recast stamps (SPELL-01-07): the
    /// spell actions' ids in slot order, the self stamp of each and the highest shared stamp. A
    /// cast since or a changed bar makes the world differ from the slots.
    #[test]
    fn the_action_slots_of_a_unit_become_its_bar_and_recasts() {
        let mut w = world();
        w.insert(
            3,
            crate::figure::Figure {
                owner: 1,
                cell: Cell::new(3, 3),
                unit_id: 833,
                job: crate::job::JobRecord {
                    task: crate::figure::KIND_UNIT,
                    ..crate::job::JobRecord::default()
                },
                ..crate::figure::Figure::default()
            },
        );
        let mut slots = [actions::FigureAction::empty(); actions::SLOTS];
        slots[0] = actions::FigureAction {
            kind: 10000,
            id: 1,
            self_until: 0,
            other_until: 0,
        };
        slots[1] = actions::FigureAction {
            kind: 9,
            id: 2461,
            self_until: 900,
            other_until: 950,
        };
        slots[2] = actions::FigureAction {
            kind: 25,
            id: 249,
            self_until: 0,
            other_until: 950,
        };
        let running = Running {
            actions: BTreeMap::from([(3u16, slots)]),
            ..Running::default()
        };
        assert!(w.take_over_running(running.clone()).is_empty());
        assert_eq!(w.spellbook(3), &[2461, 249]);
        let stamps = w.handlers.recasts.get(&3).unwrap();
        assert_eq!(stamps.spells.get(&2461), Some(&900));
        assert_eq!(stamps.spells.get(&249), None);
        assert_eq!(stamps.global, 950);
        assert!(running.is_in(&w), "an untouched world matches the slots");
        w.set_spellbook(3, vec![249]);
        assert!(!running.is_in(&w), "a changed bar differs from the slots");
        // The raise mark of the records takes over into the spell table and the figures.
        let mut w2 = world();
        w2.insert(
            3,
            crate::figure::Figure {
                owner: 1,
                cell: Cell::new(3, 3),
                unit_id: 833,
                job: crate::job::JobRecord {
                    task: crate::figure::KIND_UNIT,
                    ..crate::job::JobRecord::default()
                },
                ..crate::figure::Figure::default()
            },
        );
        let mut raised = std::collections::BTreeSet::new();
        raised.insert(3u16);
        let running = Running {
            raised,
            ..Running::default()
        };
        assert!(w2.take_over_running(running.clone()).is_empty());
        assert!(w2.handlers.spell_table.raised.contains(&3));
        assert!(w2.figure(3).unwrap().raised);
        assert!(running.is_in(&w2), "the mark matches the table");
        w2.handlers.spell_table.raised.clear();
        assert!(!running.is_in(&w2), "a missing mark differs");
    }

    /// A figure frozen only by a script (`SetFreezeFlagTrue`, 0x008D38D0 -> 0x006FCD9C) has no
    /// slot that could free it: the figure chunk's flags word is read as the save holds it
    /// (0x006B3600), so the figure stays frozen as in the original until a script lets it go.
    #[test]
    fn a_script_frozen_figure_stays_frozen_without_a_slot() {
        let mut w = world();
        w.figure_mut(2).unwrap().flags |= figure_flags::FREEZED;
        assert!(w.take_over_running(Running::default()).is_empty());
        for _ in 0..60 {
            w.step_spells();
        }
        assert!(w.figure(2).unwrap().has_flag(figure_flags::FREEZED));
        assert!(w.handlers.spell_table.is_empty());
    }

    /// The holds a retail save carries: Freeze (job 12, line 9) and Petrify (job 24, line 25)
    /// with the slot's second run already stamped (key 5 = 1). Each thaws the figure when its
    /// countdown ends; with two slots holding it, the first to end leaves it frozen and the last
    /// clears the hold and the shielded mark (0x0072A4F0, 0x0072A5A0).
    #[test]
    fn a_frozen_figure_thaws_when_its_restored_slot_ends() {
        for (spell, line) in [(41u16, 9u16), (42, 25)] {
            let mut w = world();
            w.handlers.spells.insert_row(SpellRow {
                id: spell,
                line,
                ..SpellRow::default()
            });
            w.figure_mut(2).unwrap().flags |= figure_flags::FREEZED | SHIELDED;
            let mut second = held(spell, line);
            second.xdata.insert(key::AUX_TICKS, 1);
            second.flags = slot_flags::UNFREEZE | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE;
            second.to_do = 20;
            let mut first = second.clone();
            first.to_do = 10;
            let running = Running {
                max_used: 7,
                slots: BTreeMap::from([(3, first), (5, second)]),
                lists: BTreeMap::from([(2, vec![3, 5])]),
                ..Running::default()
            };
            assert!(w.take_over_running(running).is_empty());
            assert!(w.figure(2).unwrap().has_flag(figure_flags::FREEZED));
            for _ in 0..10 {
                w.step_spells();
            }
            assert_eq!(w.handlers.spell_table.on_figure(2), &[5]);
            assert!(
                w.figure(2).unwrap().has_flag(figure_flags::FREEZED),
                "the second slot (spell {spell}) still holds it"
            );
            for _ in 0..10 {
                w.step_spells();
            }
            let f = w.figure(2).unwrap();
            assert!(!f.has_flag(figure_flags::FREEZED), "spell {spell} let go");
            assert!(!f.has_flag(SHIELDED), "spell {spell} cleared the shield");
            assert!(w.handlers.spell_table.is_empty());
        }
    }
}
