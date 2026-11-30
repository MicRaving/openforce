// SPDX-License-Identifier: GPL-3.0-or-later
//! The groups of the All tables view's "Any table" list.
//!
//! The list used to hold every decoded table in chunk order, so the equipment, text and build-tree
//! tables sat among the rest. Each table now sits under one heading, and the membership is read
//! from the data rather than kept by hand:
//!
//! * **Equipment**: the items table (2003) and every table whose `ItemID` names an item, such as
//!   `unit_equipment` (2025). The link comes from [`super::refs`].
//! * **Goods**: the goods table (2044), which the build costs name by their good id
//!   ([`super::buildtree::GOODS`]).
//! * **Text**: the text table (2016), which every `StringID` names.
//! * **Build trees**: the tables a race's build tree reads ([`super::buildtree`]): the buildings,
//!   their costs, the army units' building requirements and costs, and the upgrades.
//! * **Other tables**: everything else.
//!
//! A table is in exactly one group. The groups are listed in the order the list shows them, with
//! the catch-all last.

use super::buildtree::{
    ARMY_UNIT_BUILDINGS, ARMY_UNIT_COSTS, BUILDINGS, BUILDING_COSTS, GOODS, UPGRADES,
};
use super::refs;

/// The items table (`items`, identity `ItemID`).
pub const ITEMS: u16 = 2003;

/// The text table (`text`): the names and descriptions that `StringID` fields point at.
pub const TEXT: u16 = 2016;

/// The tables a race's build tree reads (see [`super::buildtree`]).
const BUILD_TREE_TABLES: [u16; 5] = [
    BUILDINGS,
    BUILDING_COSTS,
    ARMY_UNIT_BUILDINGS,
    ARMY_UNIT_COSTS,
    UPGRADES,
];

/// One heading of the "Any table" list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableGroup {
    Equipment,
    Goods,
    Text,
    BuildTrees,
    Other,
}

impl TableGroup {
    /// Every group, in the order the list shows them. The catch-all comes last.
    pub const ALL: [TableGroup; 5] = [
        TableGroup::Equipment,
        TableGroup::Goods,
        TableGroup::Text,
        TableGroup::BuildTrees,
        TableGroup::Other,
    ];

    /// The heading the list shows, in sentence case.
    pub fn title(self) -> &'static str {
        match self {
            TableGroup::Equipment => "Equipment",
            TableGroup::Goods => "Goods",
            TableGroup::Text => "Text",
            TableGroup::BuildTrees => "Build trees",
            TableGroup::Other => "Other tables",
        }
    }
}

/// The group a table sits under. Equipment is checked first, so a table that is both an item
/// child and a build-tree table is listed with the equipment.
pub fn group_of(chunk: u16) -> TableGroup {
    if chunk == ITEMS || refs::target(chunk, "ItemID") == Some(ITEMS) {
        TableGroup::Equipment
    } else if chunk == GOODS {
        TableGroup::Goods
    } else if chunk == TEXT {
        TableGroup::Text
    } else if BUILD_TREE_TABLES.contains(&chunk) {
        TableGroup::BuildTrees
    } else {
        TableGroup::Other
    }
}

/// The tables of `chunks` that sit under `group`, in the order given.
pub fn members(chunks: &[u16], group: TableGroup) -> Vec<u16> {
    chunks
        .iter()
        .copied()
        .filter(|&chunk| group_of(chunk) == group)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equipment_tables_are_the_items_and_the_tables_that_name_an_item() {
        assert_eq!(group_of(ITEMS), TableGroup::Equipment);
        // The unit's equipment rows name an item by `ItemID`: the link is in the reference table.
        assert_eq!(refs::target(2025, "ItemID"), Some(ITEMS));
        assert_eq!(group_of(2025), TableGroup::Equipment);
        // The item child tables are equipment too.
        assert_eq!(group_of(2004), TableGroup::Equipment);
        assert_eq!(group_of(2015), TableGroup::Equipment);
    }

    #[test]
    fn goods_text_and_build_trees_each_have_their_own_group() {
        assert_eq!(group_of(GOODS), TableGroup::Goods);
        assert_eq!(group_of(TEXT), TableGroup::Text);
        for chunk in [2029, 2031, 2001, 2028, 2036] {
            assert_eq!(group_of(chunk), TableGroup::BuildTrees, "chunk {chunk}");
        }
    }

    #[test]
    fn a_table_with_no_better_home_stays_under_other_tables() {
        // Units and their races are presets of their own; loot is keyed by item fields that are
        // not `ItemID`, so it does not count as equipment.
        assert_eq!(group_of(2024), TableGroup::Other);
        assert_eq!(group_of(2040), TableGroup::Other);
        assert_eq!(group_of(2065), TableGroup::Other);
    }

    #[test]
    fn members_keeps_the_given_order_and_each_table_has_one_group() {
        let chunks = [2024, 2016, 2025, 2003, 2001];
        assert_eq!(members(&chunks, TableGroup::Equipment), vec![2025, 2003]);
        assert_eq!(members(&chunks, TableGroup::Text), vec![2016]);
        assert_eq!(members(&chunks, TableGroup::BuildTrees), vec![2001]);
        assert_eq!(members(&chunks, TableGroup::Other), vec![2024]);
        assert!(members(&chunks, TableGroup::Goods).is_empty());
        let total: usize = TableGroup::ALL
            .iter()
            .map(|&g| members(&chunks, g).len())
            .sum();
        assert_eq!(total, chunks.len());
    }

    #[test]
    fn the_catch_all_is_last_and_the_titles_are_readable() {
        assert_eq!(TableGroup::ALL.last(), Some(&TableGroup::Other));
        for group in TableGroup::ALL {
            let title = group.title();
            assert!(!title.is_empty());
            assert!(title.chars().next().is_some_and(char::is_uppercase));
        }
        assert_eq!(TableGroup::BuildTrees.title(), "Build trees");
    }
}
