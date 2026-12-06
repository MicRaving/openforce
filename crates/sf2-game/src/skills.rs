// SPDX-License-Identifier: GPL-3.0-or-later
//! The skill tree (`SF2-HEROES-A-SKILLS`): chunk 9027, the learn test, and the skills a hero
//! learns by itself.
//!
//! A learned node adds its three numbers to the base pools of whoever learned it
//! (`src: 0x007C6850 [decomp]`). Learning costs **one** skill point (`src: 0x007CB150`,
//! `0x007C5090`); the fourth number of a node is not a price but the count of nodes that must be
//! learned before it, the first one (`Basic Character`) not counted (`src: 0x007C5160`).

use std::collections::{BTreeMap, BTreeSet};

use sf2_data::tables::Skill;
use sf2_data::LayerStack;

/// The chunk of the skill tree.
pub const SKILL_CHUNK: u16 = 9027;

/// One node of the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillRow {
    /// The record id.
    pub id: u32,
    /// The node below it in its line, 0 for none.
    pub parent: u32,
    /// Added to the armour base of the learner.
    pub armour: u16,
    /// Added to the health base.
    pub health: u16,
    /// Added to the mana base.
    pub mana: u16,
    /// How many learned nodes beyond the first the learner needs.
    pub required: u16,
}

/// One row of a node's spell manager (`SF2-SPELLS-MEM-B-LEARN`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillSpell {
    /// The spell id (chunk 9002).
    pub spell: u32,
    /// The third word: not zero grants the spell, zero revokes it.
    pub grant: bool,
}

/// The tree of the product's layer stack.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillTable {
    rows: BTreeMap<u32, SkillRow>,
    spells: BTreeMap<u32, Vec<SkillSpell>>,
}

impl SkillTable {
    /// Read chunk 9027; a stack without it gives an empty table.
    #[must_use]
    pub fn from_stack(stack: &LayerStack) -> Self {
        let mut table = Self::default();
        for resolved in stack.iter_chunk(SKILL_CHUNK) {
            let Some(skill) = Skill::of(resolved.record) else {
                continue;
            };
            let Some(id) = skill.id() else {
                continue;
            };
            table.set_spells(
                id,
                skill
                    .listed()
                    .into_iter()
                    .map(|row| SkillSpell {
                        spell: row.id,
                        grant: row.unknown_0x08 != 0,
                    })
                    .collect(),
            );
            table.insert(SkillRow {
                id,
                parent: skill.prerequisite_id().unwrap_or(0),
                armour: skill.armour().unwrap_or(0),
                health: skill.health().unwrap_or(0),
                mana: skill.mana().unwrap_or(0),
                required: skill.required_learned_nodes().unwrap_or(0),
            });
        }
        table
    }

    /// Add or replace a row.
    pub fn insert(&mut self, row: SkillRow) {
        self.rows.insert(row.id, row);
    }

    /// Replace the spell rows of a node.
    pub fn set_spells(&mut self, id: u32, rows: Vec<SkillSpell>) {
        self.spells.insert(id, rows);
    }

    /// The spell rows of a node, in the record's order.
    #[must_use]
    pub fn spells_of(&self, id: u32) -> &[SkillSpell] {
        self.spells.get(&id).map_or(&[], Vec::as_slice)
    }

    /// One node.
    #[must_use]
    pub fn get(&self, id: u32) -> Option<&SkillRow> {
        self.rows.get(&id)
    }

    /// How many nodes there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Is the table empty?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// Why a node cannot be learned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillRefusal {
    /// No such node (or no such learner).
    Unknown,
    /// Already learned.
    Learned,
    /// Fewer nodes learned than the node asks for.
    Requires,
    /// No skill point free.
    NoPoint,
    /// The parent node is not learned.
    Parent,
}

/// The learn test (`src: 0x007C5160 [decomp]`): not learned; `required <= learned - 1`, compared
/// unsigned, so a learner with nothing learned passes it; a point free; the parent learned.
///
/// # Errors
///
/// [`SkillRefusal`] names the first test that failed.
pub fn may_learn(
    table: &SkillTable,
    learned: &BTreeSet<u32>,
    points: u32,
    skill: u32,
) -> Result<(), SkillRefusal> {
    let row = table.get(skill).ok_or(SkillRefusal::Unknown)?;
    if learned.contains(&skill) {
        return Err(SkillRefusal::Learned);
    }
    let count = u32::try_from(learned.len()).unwrap_or(u32::MAX);
    if u32::from(row.required) > count.wrapping_sub(1) {
        return Err(SkillRefusal::Requires);
    }
    if points == 0 {
        return Err(SkillRefusal::NoPoint);
    }
    if row.parent != 0 && !learned.contains(&row.parent) {
        return Err(SkillRefusal::Parent);
    }
    Ok(())
}

/// Learn a node for one point (`src: 0x007CB150 [decomp]`).
///
/// # Errors
///
/// [`SkillRefusal`]; nothing changes.
pub fn learn(
    table: &SkillTable,
    learned: &mut BTreeSet<u32>,
    points: &mut u32,
    skill: u32,
) -> Result<(), SkillRefusal> {
    may_learn(table, learned, *points, skill)?;
    *points -= 1;
    learned.insert(skill);
    Ok(())
}

/// A hero spends its points by itself (`src: 0x007CB8F0 [decomp]`): the first node of its
/// record's own order that is marked as automatic and passes the test is learned, and the walk
/// starts over (the engine's learn call re-enters it). Returns the nodes learned, in order.
pub fn auto_learn(
    table: &SkillTable,
    order: &[u32],
    learned: &mut BTreeSet<u32>,
    points: &mut u32,
) -> Vec<u32> {
    let mut new = Vec::new();
    while let Some(next) = order
        .iter()
        .copied()
        .find(|&skill| may_learn(table, learned, *points, skill).is_ok())
    {
        if learn(table, learned, points, next).is_err() {
            break;
        }
        new.push(next);
    }
    new
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn table() -> SkillTable {
        let mut table = SkillTable::default();
        for (id, parent, required) in [(5, 0, 0), (6, 5, 0), (7, 6, 1), (8, 7, 2), (9, 5, 3)] {
            table.insert(SkillRow {
                id,
                parent,
                armour: 0,
                health: 240,
                mana: 160,
                required,
            });
        }
        table
    }

    #[test]
    fn a_node_needs_its_count_its_parent_and_a_point() {
        let table = table();
        let mut learned = BTreeSet::new();
        let mut points = 0;
        assert_eq!(
            may_learn(&table, &learned, points, 5),
            Err(SkillRefusal::NoPoint),
            "nothing learned passes the count test"
        );
        points = 3;
        assert_eq!(
            may_learn(&table, &learned, points, 6),
            Err(SkillRefusal::Parent)
        );
        learn(&table, &mut learned, &mut points, 5).unwrap();
        assert_eq!(
            may_learn(&table, &learned, points, 7),
            Err(SkillRefusal::Requires)
        );
        assert_eq!(
            may_learn(&table, &learned, points, 5),
            Err(SkillRefusal::Learned)
        );
        learn(&table, &mut learned, &mut points, 6).unwrap();
        learn(&table, &mut learned, &mut points, 7).unwrap();
        assert_eq!(points, 0);
        assert_eq!(
            may_learn(&table, &learned, 1, 99),
            Err(SkillRefusal::Unknown)
        );
    }

    #[test]
    fn the_automatic_walk_follows_the_order_while_points_last() {
        let table = table();
        let mut learned = BTreeSet::new();
        let mut points = 3;
        // 9 asks for 3 nodes beyond the first and comes first in the order: it waits.
        let new = auto_learn(&table, &[9, 5, 6, 7, 8], &mut learned, &mut points);
        assert_eq!(new, [5, 6, 7]);
        assert_eq!(learned, BTreeSet::from([5, 6, 7]));
        points = 2;
        auto_learn(&table, &[9, 5, 6, 7, 8], &mut learned, &mut points);
        assert_eq!(learned, BTreeSet::from([5, 6, 7, 8, 9]));
        assert_eq!(points, 0);
    }
}
