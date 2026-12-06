// SPDX-License-Identifier: GPL-3.0-or-later
//! Avatar experience and the level-up loop (`SF2-RULES-A-XPTABLE`).
//!
//! The XP table is chunk `9012`: 31 records of `(u16 level, u32 xp)` whose levels run 1..31 and
//! whose xp column rises strictly, 0 at level 1 and 430,000,000 at 31 (`src: 0x006f2306 [list]`
//! the accessor takes a `u16` key; `SF2-DB-FIELD-9012`, `[data]`). `CScriptActionGiveAvatarXP`
//! (`ScriptActionGiveAvatarXP(player, amount)`) adds the amount to that player's avatar; the
//! engine clamps one grant so it cannot pass the table's last row, levels while
//! `xp >= table[level + 1]`, gives one skill point per level, and then raises every hero below
//! `(avatarLevel x 4 + 3) / 5` to that level (`src: 0x008632a0 [decomp]` the script action,
//! `0x007cba20 [decomp]` the loop, `0x007d6730 [decomp]` the counter set, `0x007c5100 [decomp]`
//! the point).
//!
//! A level-up changes no pool by itself; what a hero gains comes from the skill nodes the new
//! point buys (`SF2-HEROES-A-STATS`). The roster (`heroes`) carries each hero's own points;
//! [`AvatarXp::heroes`] counts the raises.

use sf2_data::{LayerStack, Value};

use crate::world::{EntityClass, World};

/// The chunk that holds the experience table (`SF2-DB`, `SF2-RULES-A-XPTABLE`).
pub const XP_TABLE: u16 = 9012;

/// The unit table of a hero (`SF2-DB-UNITID`: 3 is the hero table, chunk 9049).
pub const HERO_CATEGORY: u32 = 3;

/// One row of the experience table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XpRow {
    /// The level the row opens (`u16` at +0x00, `SF2-DB-FIELD-9012`).
    pub level: u16,
    /// The experience this level needs (`u32` at +0x02).
    pub xp: u32,
}

/// The experience table of the product's layer stack (`SF2-RULES-A-XPTABLE`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XpTable {
    rows: Vec<XpRow>,
}

impl XpTable {
    /// Read chunk `9012` from the newest layer that carries it: 31 `(u16 level, u32 xp)`
    /// records in level order (`SF2-DB-FIELD-9012`). A stack without the chunk gives an empty
    /// table, which levels nothing.
    #[must_use]
    pub fn from_stack(stack: &LayerStack) -> XpTable {
        let Some((_, chunk)) = stack.top_chunk(XP_TABLE) else {
            return XpTable::default();
        };
        let Some(records) = chunk.records() else {
            return XpTable::default();
        };
        let mut rows: Vec<XpRow> = records
            .iter()
            .filter_map(
                |record| match (record.fields.first(), record.fields.get(1)) {
                    (Some(Value::U16(level)), Some(Value::U32(xp))) => Some(XpRow {
                        level: *level,
                        xp: *xp,
                    }),
                    _ => None,
                },
            )
            .collect();
        rows.sort_by_key(|row| row.level);
        XpTable { rows }
    }

    /// How many levels the table knows (31 on every shipped product).
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Is the table empty (a world without the chunk)?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The xp a level needs, `None` for a level the table does not carry.
    #[must_use]
    pub fn xp_for(&self, level: u16) -> Option<u32> {
        self.rows
            .iter()
            .find(|row| row.level == level)
            .map(|row| row.xp)
    }

    /// The last row's xp: the ceiling a single grant is cut below (`SF2-RULES-A-XPTABLE`).
    #[must_use]
    pub fn last_xp(&self) -> u32 {
        self.rows.last().map_or(0, |row| row.xp)
    }
}

/// One player's avatar experience (`SF2-RULES-A-XPTABLE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AvatarXp {
    /// The experience counter (the engine's `u32` at RPG data +0x90).
    pub xp: u32,
    /// The avatar's level.
    pub level: u16,
    /// Skill/attribute points the avatar has earned (+1 per level).
    pub skill_points: u32,
    /// Heroes raised by this player's level-ups, each with the points it earned (+1 per raise).
    pub heroes: u32,
}

impl Default for AvatarXp {
    fn default() -> Self {
        AvatarXp {
            xp: 0,
            level: 1,
            skill_points: 0,
            heroes: 0,
        }
    }
}

/// The level a hero has beside an avatar of this level: `(L x 4 + 3) / 5` (`src: 0x007CBA20`,
/// `0x007CCAA0 [decomp]`).
#[must_use]
pub fn hero_level_for(avatar_level: u16) -> u16 {
    avatar_level.saturating_mul(4).saturating_add(3) / 5
}

/// What one XP grant did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct XpGain {
    /// The amount actually added after the clamp.
    pub added: u32,
    /// How many levels the avatar gained.
    pub levels: u16,
    /// How many heroes were raised.
    pub heroes: u32,
}

impl World {
    /// The product's experience table (`None` when the world was built without a layer stack,
    /// which is [`XpTable::default`] here).
    #[must_use]
    pub fn xp_table(&self) -> &XpTable {
        &self.xp_table
    }

    /// One player's avatar experience. The first read of a player the map knows starts it at
    /// level 1 with 0 xp (the engine's avatar record carries the level; not modelled yet).
    #[must_use]
    pub fn avatar_xp(&self, player: &str) -> Option<AvatarXp> {
        self.xp.get(player).copied()
    }

    /// `ScriptActionGiveAvatarXP(player, amount)`: add `amount` to the player's avatar and run
    /// the level-up loop (`SF2-RULES-A-XPTABLE`). A player the map does not have, a grant of 0
    /// and a world without the table change nothing.
    pub fn add_avatar_xp(&mut self, player: &str, amount: u32) -> XpGain {
        if amount == 0 || self.xp_table.is_empty() || !self.has_player(player) {
            return XpGain::default();
        }
        let mut avatar = self.xp.get(player).copied().unwrap_or_default();
        // "A single grant is clamped so it cannot pass the table's last row": the grant is cut
        // to `lastXP - currentXP - 1` (`SF2-RULES-A-XPTABLE`).
        let last = self.xp_table.last_xp();
        let ceiling = last.saturating_sub(avatar.xp).saturating_sub(1);
        let added = amount.min(ceiling);
        avatar.xp = avatar.xp.saturating_add(added);
        let mut gain = XpGain {
            added,
            ..XpGain::default()
        };
        // "while xp >= table[level + 1]": one level, one point, then the heroes (§A-XPTABLE).
        while self
            .xp_table
            .xp_for(avatar.level.saturating_add(1))
            .is_some_and(|needed| avatar.xp >= needed)
        {
            avatar.level += 1;
            avatar.skill_points += 1;
            gain.levels += 1;
            let target = hero_level_for(avatar.level);

            let raised = self.raise_heroes(player, target);
            gain.heroes += raised;
            avatar.heroes += raised;
        }
        self.xp.insert(player.to_string(), avatar);
        gain
    }

    /// Raise every hero of `player` below `target` to it, one point each
    /// (`SF2-RULES-A-XPTABLE`): the roster's entries, and the living hero figures no entry names
    /// (a figure a map placed or a test spawned; the engine knows heroes only through the roster).
    /// Returns how many heroes were raised.
    fn raise_heroes(&mut self, player: &str, target: u16) -> u32 {
        let rostered: Vec<u32> = self.rpg.get(player).map_or_else(Vec::new, |r| {
            r.heroes.values().map(|h| h.sheet.unit.id).collect()
        });
        let mut raised = u32::try_from(self.raise_roster(player, target).len()).unwrap_or(0);
        for entity in &mut self.entities {
            if !entity.alive
                || entity.class != EntityClass::Figure
                || entity.owner.as_deref() != Some(player)
                || entity.unit.map(|unit| unit.category) != Some(HERO_CATEGORY)
                || entity.unit.is_some_and(|unit| rostered.contains(&unit.id))
                || entity.level >= target
            {
                continue;
            }
            entity.level = target;
            if let Some(stats) = entity.stats.as_mut() {
                stats.level = target;
            }
            raised += 1;
        }
        raised
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(AvatarXp {
    xp,
    level,
    skill_points,
    heroes
});

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> XpTable {
        XpTable {
            rows: vec![
                XpRow { level: 1, xp: 0 },
                XpRow { level: 2, xp: 80 },
                XpRow { level: 3, xp: 270 },
                XpRow { level: 4, xp: 650 },
            ],
        }
    }

    #[test]
    fn the_table_reads_levels_and_their_experience() {
        let table = table();
        assert_eq!(table.len(), 4);
        assert_eq!(table.xp_for(2), Some(80));
        assert_eq!(table.xp_for(9), None);
        assert_eq!(table.last_xp(), 650);
    }

    #[test]
    fn a_level_needs_at_least_its_row_and_heroes_follow_the_hero_rule() {
        // (4L+3)/5 for L = 2..4: 2, 3, 3.
        for (level, target) in [(1u16, 1u16), (2, 2), (3, 3), (4, 3), (30, 24)] {
            assert_eq!(hero_level_for(level), target, "L {level}");
        }
    }

    #[test]
    fn the_default_avatar_starts_at_level_one() {
        let avatar = AvatarXp::default();
        assert_eq!((avatar.xp, avatar.level, avatar.skill_points), (0, 1, 0));
    }
}
