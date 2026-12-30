// SPDX-License-Identifier: GPL-3.0-or-later
//! The inventory's sort button (`<>btSort`, command 0x1FC7; UI-01-372).
//!
//! The handler (0x0062A9C0) has one sorter for each of the pages 0x01, 0x08, 0x10, 0x19 and
//! 0x26, and each reads and writes its own page only. Every other page keeps its order - above
//! all the race boards 0x1A..0x25, whose order is the worker's plan row.

use sf_game::loot::InventoryEntry;

/// What the sorters read of an item. `None` where the original's lookup finds no row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SortKey {
    /// `ItemType2`.
    pub kind2: u8,
    /// `MerchantPurchasePrice` (0x00649630).
    pub price: u32,
    /// Flag 4 of the item: a quest item.
    pub quest: bool,
    /// The item's first requirement `{skill, specialisation, level}` (chunk 2017).
    pub requirement: Option<[u8; 3]>,
    /// The first requirement of the spell in the item's first effect slot (chunks 2014, 2002).
    pub spell: Option<[u8; 3]>,
    /// The race of the building or unit a plan unlocks; 0 for a building or unit without a row.
    pub race: Option<u8>,
}

/// The rank of an equipment item's `ItemType2` (0x0062E0B0's table): one-handed weapon, two-handed
/// weapon, ranged weapon, shield, chest and robe, legs, helm, ring, whole body, alliance item,
/// then 4 and 5.
fn equipment_rank(kind2: u8) -> u8 {
    const RANK: [u8; 13] = [8, 6, 7, 12, 13, 9, 1, 2, 4, 6, 10, 3, 11];
    usize::from(kind2)
        .checked_sub(1)
        .and_then(|i| RANK.get(i).copied())
        .unwrap_or(0)
}

/// Whether the later item `b` belongs before the earlier item `a` on `page`. `None`: an item
/// lacks what the page sorts by, and the original then writes nothing at all.
fn swaps(page: u8, a: (u16, &SortKey), b: (u16, &SortKey)) -> Option<bool> {
    let ((id_a, a), (id_b, b)) = (a, b);
    Some(match page {
        // 0x0062E0B0: by kind, the dearer first, the higher id first.
        0x01 => {
            let (ra, rb) = (equipment_rank(a.kind2), equipment_rank(b.kind2));
            rb < ra || (rb == ra && (b.price, id_b) > (a.price, id_a))
        }
        // 0x0062E900: by the spell's requirement, the highest first.
        0x08 => (b.spell?, id_b) > (a.spell?, id_a),
        // 0x0062DC60: by the first requirement, the highest first; an item without one gives way
        // to one with it, but the other pairs go by the id.
        0x10 => match (a.requirement, b.requirement) {
            (Some(ra), Some(rb)) => (rb, id_b) > (ra, id_a),
            (None, Some(_)) => true,
            _ => id_b > id_a,
        },
        // 0x0062ED80: by race, the highest first; race 0 last.
        0x19 => {
            let (ra, rb) = (a.race?, b.race?);
            rb != 0 && (ra == 0 || (rb, id_b) > (ra, id_a))
        }
        // 0x0062E450: quest items first and in the order they stand, then the dearer first.
        0x26 => !a.quest && (b.quest || (b.price, id_b) > (a.price, id_a)),
        _ => return None,
    })
}

/// Sort the page `shown` of a player's bag the way the original does: its exchange sort (every
/// later item is held against the place, and takes it when it belongs before), which matters
/// because page 0x10's rule is no total order. `page_of` gives an entry's page when the entry
/// itself does not carry one, `key_of` what the sorter reads of an item. False when nothing was
/// written: the page has no sorter, or an item on it lacks its row.
pub fn sort_inventory(
    entries: &mut [InventoryEntry],
    shown: u8,
    page_of: impl Fn(u16) -> u8,
    key_of: impl Fn(u16) -> Option<SortKey>,
) -> bool {
    if !matches!(shown, 0x01 | 0x08 | 0x10 | 0x19 | 0x26) {
        return false;
    }
    let mut rows: Vec<(u16, u16, SortKey, usize)> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let page = if entry.page == 0 {
            page_of(entry.item)
        } else {
            entry.page
        };
        if page != shown {
            continue;
        }
        let Some(key) = key_of(entry.item) else {
            return false;
        };
        rows.push((entry.slot, entry.item, key, index));
    }
    rows.sort_by_key(|r| r.0);
    for i in 0..rows.len() {
        for j in i + 1..rows.len() {
            let (Some(a), Some(b)) = (rows.get(i), rows.get(j)) else {
                continue;
            };
            match swaps(shown, (a.1, &a.2), (b.1, &b.2)) {
                Some(true) => rows.swap(i, j),
                Some(false) => {}
                None => return false,
            }
        }
    }
    for (slot, row) in (0u16..).zip(rows) {
        if let Some(entry) = entries.get_mut(row.3) {
            entry.page = shown;
            entry.slot = slot;
        }
    }
    true
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn entry(slot: u16, item: u16, page: u8) -> InventoryEntry {
        InventoryEntry {
            slot,
            item,
            count: 1,
            page,
        }
    }

    /// The page's items after a sort, in slot order.
    fn sorted(page: u8, items: &[(u16, SortKey)]) -> Vec<u16> {
        let keys: BTreeMap<u16, SortKey> = items.iter().copied().collect();
        let mut e: Vec<_> = (0u16..)
            .zip(items)
            .map(|(slot, (item, _))| entry(slot, *item, page))
            .collect();
        sort_inventory(&mut e, page, |_| 0, |i| keys.get(&i).copied());
        e.sort_by_key(|e| e.slot);
        e.iter().map(|e| e.item).collect()
    }

    fn worn(kind2: u8, price: u32) -> SortKey {
        SortKey {
            kind2,
            price,
            ..SortKey::default()
        }
    }

    #[test]
    fn equipment_goes_by_kind_then_price_then_id() {
        let items = [
            (1, worn(11, 9)),
            (2, worn(1, 9)),
            (3, worn(10, 5)),
            (4, worn(2, 7)),
            (5, worn(7, 1)),
            (6, worn(7, 3)),
            (7, worn(7, 3)),
            (8, worn(8, 99)),
            (9, worn(12, 1)),
            (10, worn(9, 1)),
        ];
        assert_eq!(sorted(0x01, &items), [7, 6, 5, 8, 9, 10, 4, 3, 2, 1]);
    }

    #[test]
    fn spells_go_by_their_requirement() {
        let spell = |r| SortKey {
            spell: Some(r),
            ..SortKey::default()
        };
        let items = [
            (1, spell([4, 1, 2])),
            (2, spell([4, 2, 1])),
            (3, spell([5, 0, 1])),
            (4, spell([4, 2, 1])),
        ];
        assert_eq!(sorted(0x08, &items), [3, 4, 2, 1]);
        // One spell without a row: nothing is written.
        let items = [(1, spell([4, 1, 2])), (2, SortKey::default())];
        assert_eq!(sorted(0x08, &items), [1, 2]);
    }

    #[test]
    fn runes_without_a_requirement_follow_the_originals_pairs() {
        let rune = |r| SortKey {
            requirement: r,
            ..SortKey::default()
        };
        // The one with a requirement comes up over the one without ...
        assert_eq!(
            sorted(0x10, &[(9, rune(None)), (1, rune(Some([0, 0, 5])))]),
            [1, 9]
        );
        // ... but standing first it gives way to a higher id.
        assert_eq!(
            sorted(0x10, &[(1, rune(Some([0, 0, 5]))), (9, rune(None))]),
            [9, 1]
        );
        assert_eq!(
            sorted(
                0x10,
                &[(1, rune(Some([0, 0, 5]))), (2, rune(Some([0, 0, 12])))]
            ),
            [2, 1]
        );
    }

    #[test]
    fn plans_go_by_race_and_miscellany_by_price() {
        let plan = |race| SortKey {
            race: Some(race),
            ..SortKey::default()
        };
        let items = [(1, plan(0)), (2, plan(1)), (3, plan(6)), (4, plan(1))];
        assert_eq!(sorted(0x19, &items), [3, 4, 2, 1]);
        let misc = |quest, price| SortKey {
            quest,
            price,
            ..SortKey::default()
        };
        let items = [
            (1, misc(false, 5)),
            (2, misc(true, 0)),
            (3, misc(false, 8)),
            (4, misc(true, 90)),
        ];
        assert_eq!(sorted(0x26, &items), [2, 4, 3, 1]);
    }

    /// Only the shown page moves; the race boards and a page that has to be looked up keep theirs.
    #[test]
    fn every_other_page_keeps_its_places() {
        let mut e = vec![
            entry(0, 50, 1),
            entry(1, 10, 1),
            entry(2, 60, 0),
            entry(0, 10, 0x1A),
            entry(5, 20, 0x1A),
        ];
        let page_of = |item: u16| if item == 60 { 0x10 } else { 1 };
        let key = |item: u16| Some(worn(7, u32::from(100 - item)));
        assert!(sort_inventory(&mut e, 1, page_of, key));
        let rows: Vec<_> = e.iter().map(|e| (e.page, e.slot, e.item)).collect();
        assert_eq!(
            rows,
            [
                (1, 1, 50),
                (1, 0, 10),
                (0, 2, 60),
                (0x1A, 0, 10),
                (0x1A, 5, 20)
            ]
        );
        assert!(!sort_inventory(&mut e, 0x1A, page_of, key));
    }
}
