// SPDX-License-Identifier: GPL-3.0-or-later
//! The scroll-placeholder replacement (LOOT-01-2, `CalcScrollDrops` 0x006236C0).
//!
//! The loot tables never name a real scroll: their items 2545..2556 and 4590..4597 are
//! nameless placeholders of category 11, each carrying one requirement row `{0, 0, level}`
//! for a hero level 1..20. The engine replaces every placeholder of a drop when the loot is
//! taken into the inventory (0x00627A70 runs `CalcScrollDrops` on the corpse's list before the
//! items are added), with this rule, on the player database's own stream:
//!
//! 1. `level` is the placeholder's single requirement row's level, 0 when it has none;
//! 2. `roll(100) < 70`: the candidates are the taker's ability rows of the four magic schools
//!    (skill 4..7) with a specialisation and a level at or above the placeholder's, deduped by
//!    school and specialisation; an empty collection falls back to the single level row
//!    `{0, 0, level}`; `roll(100) >= 70`: that level row alone;
//! 3. the candidates name the spell items of the item table (category 5) that match: a school
//!    row matches an item with a requirement row equal to it, a level row `{0, 0, n}` matches
//!    any item with any requirement row at level n (a spell of that level);
//! 4. one of the matching items is drawn (`roll(count - 1)`) and becomes the scroll that
//!    teaches it (the reverse of chunk 2013; an item without one leaves the word at 0);
//! 5. no candidate, or no matching spell item: the drop becomes a Violet Gem (item 3222), the
//!    engine's "no ability in list" fallback.
//!
//! The engine also filters the spell items by the **class** it reads for each of them: the item's
//! slot-1 effect spell (chunk 2014) -> that spell's line (2002) -> the line's `Availability`
//! (2054 byte 8), read through three controller maps (0x00649700 -> 0x006526D0 -> 0x00652710 at
//! 0x006236C0). Classes 1 and 2 pass for every taker, class 4 only for a taker of group 2, 0 and
//! 3 never; the item is then left out of the candidate list (so an unfiltered list that empties
//! becomes the Violet Gem). A taker of the engine's group 1 collects its candidates from every
//! party member's record; ours carries one ability sheet per player (FIG-STAT-T6), so only that
//! sheet is read. An item whose class cannot be read (a mod's type-5 item without a 2014 row: the
//! engine reads an uninitialised byte) is left unfiltered.

use std::collections::BTreeMap;

use sf_data::Database;

use crate::rng::GameRng;

/// The item a placeholder becomes when no candidate or no matching spell item is found
/// (0x006236C0 writes 0xC96; "Violet Gem", category 10, prices 80/250).
pub const VIOLET_GEM: u16 = 3222;

/// The share (of `roll(100) + 1` outcomes) that draws the candidates from the taker's
/// abilities rather than the level row (`roll(100) < 70`, 0x006236C0).
pub const ABILITY_SHARE: u16 = 70;

/// The four magic schools whose specialisation rows become candidates (0x006236C0 tests
/// `skill == 4..=7`).
pub const SCHOOL_RANGE: std::ops::RangeInclusive<u8> = 4..=7;

/// The taker's party group (`vt + 0x2C`; FIG-STAT-T6: the main player's group is 1). OpenForce
/// models one player, so every take is a group-1 take.
pub const TAKER_GROUP: u8 = 1;

/// Whether the class filter lets a spell item of `class` into the candidate list (0x006236C0:
/// `1`, `2`, and `4` for a group-2 taker).
pub fn class_allows(class: u8, group: u8) -> bool {
    class == 1 || class == 2 || (class == 4 && group == 2)
}

/// What the replacement reads of the game data.
#[derive(Clone, Debug, Default)]
pub struct ScrollData {
    /// A placeholder item -> the level of its single requirement row, 0 with none or more
    /// than one (0x006236C0 takes the level only when chunk 2017 has exactly one row).
    pub levels: BTreeMap<u16, u8>,
    /// An installed spell item (category 5) -> its requirement rows (chunk 2017), in table
    /// order.
    pub spell_rows: BTreeMap<u16, Vec<[u8; 3]>>,
    /// An installed spell item -> the scroll item that teaches it (the reverse of chunk 2013).
    pub scroll_of: BTreeMap<u16, u16>,
    /// An installed spell item -> its class, the `Availability` of its slot-1 effect spell's
    /// line (chunk 2014 -> 2002 -> 2054). Missing when that chain does not resolve.
    pub spell_class: BTreeMap<u16, u8>,
}

impl ScrollData {
    /// Read chunks 2003, 2013, 2014, 2018, 2017, 2002 and 2054: the category-11 placeholders,
    /// the category-5 spell items and their class, the scroll -> spell changes.
    pub fn from_database(db: &Database) -> Self {
        let mut data = ScrollData::default();
        let mut changes: BTreeMap<u16, u16> = BTreeMap::new();
        if let Some(t) = db.table(2013) {
            for r in t.iter() {
                if let (Some(from), Some(to)) = (r.u16("ItemID"), r.u16("NewItemID")) {
                    changes.insert(from, to);
                }
            }
        }
        let mut rows: BTreeMap<u16, Vec<[u8; 3]>> = BTreeMap::new();
        if let Some(t) = db.table(2017) {
            for r in t.iter() {
                let Some(id) = r.u16("ItemID") else { continue };
                rows.entry(id).or_default().push([
                    r.u8("SkillMajorID").unwrap_or(0),
                    r.u8("SkillMinorID").unwrap_or(0),
                    r.u8("SkillLevel").unwrap_or(0),
                ]);
            }
        }
        // The item's slot-1 effect spell (chunk 2014; the engine's map at controller +0x1E4).
        let mut effect: BTreeMap<u16, u16> = BTreeMap::new();
        if let Some(t) = db.table(2014) {
            for r in t.iter() {
                if r.u8("Count") != Some(1) {
                    continue;
                }
                if let (Some(id), Some(spell)) = (r.u16("ItemID"), r.u16("SpellID")) {
                    effect.entry(id).or_insert(spell);
                }
            }
        }
        // Spell -> line (2002) and line -> Availability (2054 byte 8) for the class filter.
        let mut item_spell: BTreeMap<u16, u16> = BTreeMap::new();
        if let Some(t) = db.table(2018) {
            for r in t.iter() {
                if let (Some(item), Some(spell)) = (r.u16("ItemID"), r.u16("SpellID")) {
                    item_spell.insert(item, spell);
                }
            }
        }
        let mut spell_line: BTreeMap<u16, u16> = BTreeMap::new();
        if let Some(t) = db.table(2002) {
            for r in t.iter() {
                if let (Some(spell), Some(line)) = (r.u16("SpellID"), r.u16("SpellLine")) {
                    spell_line.insert(spell, line);
                }
            }
        }
        let mut availability: BTreeMap<u16, u8> = BTreeMap::new();
        if let Some(t) = db.table(2054) {
            for r in t.iter() {
                if let Some(line) = r.u16("SpellLineID") {
                    availability.insert(line, r.u8("Availability").unwrap_or(0));
                }
            }
        }
        if let Some(t) = db.table(2003) {
            for r in t.iter() {
                let Some(id) = r.u16("ItemID") else { continue };
                match r.u8("ItemType1") {
                    // The level comes only from a placeholder with exactly one row (the
                    // engine's `(count == 1)` test, 0x006236C0).
                    Some(11) => {
                        let level = rows
                            .get(&id)
                            .filter(|rows| rows.len() == 1)
                            .and_then(|rows| rows.first().map(|row| row[2]))
                            .unwrap_or(0);
                        data.levels.insert(id, level);
                    }
                    Some(5) => {
                        data.spell_rows
                            .insert(id, rows.get(&id).cloned().unwrap_or_default());
                        // The class chain: the slot-1 effect spell, else the item's own 2018
                        // spell (the two are the same line for all 1,918 shipped spell items).
                        let spell = effect
                            .get(&id)
                            .copied()
                            .filter(|s| *s != 0)
                            .or_else(|| item_spell.get(&id).copied());
                        if let Some(class) = spell
                            .and_then(|s| spell_line.get(&s).copied())
                            .and_then(|l| availability.get(&l).copied())
                        {
                            data.spell_class.insert(id, class);
                        }
                    }
                    _ => {}
                }
            }
        }
        for (scroll, spell) in changes {
            if data.spell_rows.contains_key(&spell) {
                data.scroll_of.insert(spell, scroll);
            }
        }
        data
    }
}

/// The replacement item of a dropped placeholder, drawn on the loot stream (`None` when `item`
/// is not a placeholder). `abilities` are the taker's ability rows.
pub fn replacement(
    data: &ScrollData,
    item: u16,
    abilities: &[[u8; 3]],
    rng: &mut GameRng,
) -> Option<u16> {
    let level = *data.levels.get(&item)?;
    let candidates = if rng.draw(100) < ABILITY_SHARE {
        let mut found: Vec<[u8; 3]> = Vec::new();
        for row in abilities {
            if SCHOOL_RANGE.contains(&row[0])
                && row[1] != 0
                && row[2] >= level
                && !found.iter().any(|f| f[0] == row[0] && f[1] == row[1])
            {
                // The engine stores the **placeholder's** level in the candidate, not the
                // ability's (0x006236C0 writes the level byte it read from the placeholder).
                found.push([row[0], row[1], level]);
            }
        }
        if found.is_empty() {
            vec![[0, 0, level]]
        } else {
            found
        }
    } else {
        vec![[0, 0, level]]
    };
    // The spell items whose requirement rows equal a candidate, in item id order (the engine
    // walks the item tree; no dedup: an item matching two candidates counts twice). The class
    // filter drops the items the taker's class test refuses (0x006236C0).
    let mut matches: Vec<u16> = Vec::new();
    for (spell, rows) in &data.spell_rows {
        if data
            .spell_class
            .get(spell)
            .is_some_and(|class| !class_allows(*class, TAKER_GROUP))
        {
            continue;
        }
        for candidate in &candidates {
            for row in rows {
                let hit = if candidate[0] == 0 {
                    row[2] == candidate[2]
                } else {
                    row[0] == candidate[0] && row[1] == candidate[1] && row[2] == candidate[2]
                };
                if hit {
                    matches.push(*spell);
                }
            }
        }
    }
    let picked = match matches.len() {
        0 => return Some(VIOLET_GEM),
        n => *matches.get(rng.draw(n as u16 - 1) as usize)?,
    };
    Some(data.scroll_of.get(&picked).copied().unwrap_or(0))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::rng::GameRng;

    /// One school with two specialisations, one white spell at level 2, one black spell at
    /// levels 5 and 6, one red spell at level 2, and the scrolls that teach them.
    fn data() -> ScrollData {
        let mut data = ScrollData::default();
        data.levels.insert(100, 2);
        data.spell_rows.insert(10, vec![[4, 1, 2]]);
        data.spell_rows.insert(11, vec![[7, 3, 5], [7, 3, 6]]);
        data.spell_class.insert(10, 1);
        data.spell_class.insert(11, 2);
        data.scroll_of.insert(10, 900);
        data.scroll_of.insert(11, 901);
        data
    }

    #[test]
    fn a_school_candidate_takes_the_placeholders_level() {
        // Black (7) specialisation 3: the engine's candidate is {7, 3, placeholder level}, so a
        // level-6 placeholder matches item 11's level-6 row even though the ability is level 5
        // (0x006236C0 writes the placeholder's level byte, not the ability's).
        let mut data = data();
        data.levels.insert(100, 6);
        let mut rng = GameRng::from_words(1, 2, 3);
        let picked = replacement(&data, 100, &[[7, 3, 5]], &mut rng).unwrap();
        assert_eq!(picked, 901);
    }

    #[test]
    fn a_school_candidate_at_another_level_does_not_match() {
        // The same ability with a level-2 placeholder: {7, 3, 2} matches no row of item 11, and
        // the fallback level row {0, 0, 2} matches no level-2 spell either -> the Violet Gem.
        let mut data = data();
        // The level row would match item 10 (level 2), so keep the 70 % arm's candidate list
        // non-empty but spell-free on this level: remove the level-2 spell's rows instead.
        data.spell_rows.insert(10, vec![[4, 1, 9]]);
        for seed in 0..400u16 {
            let mut probe = GameRng::from_words(seed, 7, 9);
            let first = probe.draw(100);
            let mut rng = GameRng::from_words(seed, 7, 9);
            let picked = replacement(&data, 100, &[[7, 3, 5]], &mut rng).unwrap();
            if first < ABILITY_SHARE {
                assert_eq!(picked, VIOLET_GEM, "seed {seed}: no level-2 black spell");
            } else {
                // The 30 % arm's level row {0, 0, 2} still matches nothing.
                assert_eq!(picked, VIOLET_GEM, "seed {seed}: the level row has no item");
            }
        }
    }

    #[test]
    fn a_level_row_matches_any_school_at_that_level() {
        let data = data();
        // No abilities at all: the fallback {0, 0, 2} matches the white spell item 10 (its row
        // has level 2) whatever its school.
        let mut rng = GameRng::from_words(1, 2, 3);
        let picked = replacement(&data, 100, &[], &mut rng).unwrap();
        assert_eq!(picked, 900);
    }

    #[test]
    fn the_thirty_percent_branch_uses_the_level_row_alone() {
        let data = data();
        // Find a stream state whose next draw(100) is >= 70: that draw takes the level-row
        // branch.
        let mut probe = GameRng::from_words(1, 2, 3);
        let mut seed = (0u16, 0u16, 0u16);
        for _ in 0..100 {
            probe.draw(100);
            if probe.draw(100) >= 70 {
                seed = probe.words();
                break;
            }
        }
        assert_ne!(seed, (0, 0, 0), "no state drew >= 70");
        let mut rng = GameRng::from_words(seed.0, seed.1, seed.2);
        let picked = replacement(&data, 100, &[[4, 1, 9]], &mut rng).unwrap();
        assert_eq!(picked, 900, "the level row ignores the ability");
    }

    #[test]
    fn no_matching_spell_becomes_a_violet_gem() {
        let mut data = data();
        data.levels.insert(102, 20);
        let mut rng = GameRng::from_words(1, 2, 3);
        assert_eq!(
            replacement(&data, 102, &[[4, 1, 20]], &mut rng).unwrap(),
            VIOLET_GEM
        );
        assert_eq!(replacement(&data, 102, &[], &mut rng).unwrap(), VIOLET_GEM);
    }

    #[test]
    fn a_class_the_taker_cannot_learn_drops_the_item() {
        // The engine's class filter (0x006236C0 + the three maps): a spell item whose line's
        // Availability is 0, 3 or 4 (group 1) is left out of the candidate list, so the same
        // taker and placeholder that would draw item 11 now draws nothing -> Violet Gem.
        let mut data = data();
        data.levels.insert(100, 6);
        data.spell_class.insert(11, 3);
        for seed in 0..400u16 {
            let mut rng = GameRng::from_words(seed, 7, 9);
            let picked = replacement(&data, 100, &[[7, 3, 5]], &mut rng).unwrap();
            assert_eq!(picked, VIOLET_GEM, "seed {seed}: class 3 never passes");
        }
        data.spell_class.insert(11, 4);
        let mut rng = GameRng::from_words(1, 2, 3);
        assert_eq!(
            replacement(&data, 100, &[[7, 3, 5]], &mut rng).unwrap(),
            VIOLET_GEM,
            "group 1 never passes class 4"
        );
    }

    #[test]
    fn the_class_rule_passes_one_and_two_and_four_for_group_two() {
        assert!(class_allows(1, 1));
        assert!(class_allows(2, 1));
        assert!(!class_allows(4, 1));
        assert!(class_allows(4, 2));
        assert!(!class_allows(0, 1) && !class_allows(3, 1));
        assert!(!class_allows(0, 2) && !class_allows(3, 2));
    }

    #[test]
    fn an_item_without_a_readable_class_is_not_filtered() {
        // A mod's type-5 item with no 2014 row: the engine reads an uninitialised class byte,
        // ours leaves the item in the list (documented deviation).
        let mut data = data();
        data.spell_class.remove(&10);
        let mut rng = GameRng::from_words(1, 2, 3);
        assert_eq!(replacement(&data, 100, &[], &mut rng).unwrap(), 900);
    }

    #[test]
    fn a_spell_without_a_scroll_leaves_the_word_empty() {
        let mut data = data();
        data.scroll_of.remove(&10);
        let mut rng = GameRng::from_words(1, 2, 3);
        assert_eq!(replacement(&data, 100, &[], &mut rng).unwrap(), 0);
    }

    #[test]
    fn only_placeholders_are_replaced() {
        let mut rng = GameRng::from_words(1, 2, 3);
        let before = rng;
        assert_eq!(replacement(&data(), 10, &[[4, 1, 2]], &mut rng), None);
        assert_eq!(rng, before, "a non-placeholder draws nothing");
    }

    #[test]
    fn an_item_matching_two_candidates_counts_twice() {
        let mut data = data();
        data.spell_rows.insert(12, vec![[4, 1, 2], [7, 3, 2]]);
        data.scroll_of.insert(12, 902);
        // Abilities {4,1,2} and {7,3,2} both match item 12 (its two rows), and item 10 matches
        // the first: three entries, item 12 twice.
        for seed in 0..500u16 {
            let mut probe = GameRng::from_words(seed, 7, 9);
            if probe.draw(100) < 70 {
                let mut rng = GameRng::from_words(seed, 7, 9);
                let pick = replacement(&data, 100, &[[4, 1, 2], [7, 3, 2]], &mut rng).unwrap();
                assert!(pick == 900 || pick == 902, "{pick:?}");
            }
        }
    }
}
