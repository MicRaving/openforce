// SPDX-License-Identifier: GPL-3.0-or-later
//! Figure attributes (FIG-STAT-01..03).
//!
//! A figure carries 17 attribute blocks. Each is a base value, a flat equipment bonus and a
//! percentage buff; Life, Mana and Stamina also carry the amount used up (damage taken for Life),
//! so their current value is `max - used`.

/// One attribute block.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Attribute {
    pub base: u16,
    /// Flat bonus from equipment.
    pub equip: i16,
    /// Percentage buff: `max` is scaled by `(100 + buff) / 100`.
    pub buff: i8,
    /// The block's type byte (kept, meaning not established).
    pub kind: u8,
    /// Amount used up. Only Life, Mana and Stamina have it; 0 for the others.
    pub used: u16,
}

impl Attribute {
    /// The current maximum: `(base + equip) * (100 + buff) / 100`, truncated, 0 when
    /// `base + equip <= 0`. The engine tests the sum with `base` read as signed and multiplies
    /// with it read as unsigned; both are reproduced.
    pub fn max(&self) -> u16 {
        let signed_sum = i32::from(self.base as i16) + i32::from(self.equip);
        if signed_sum <= 0 {
            return 0;
        }
        let sum = u32::from(self.base).wrapping_add(i32::from(self.equip) as u32);
        let scale = (i32::from(self.buff) + 100) as u32;
        (sum.wrapping_mul(scale) / 100) as u16
    }

    /// `max - used`. Not clamped: a block whose max fell below `used` reads negative, as in the
    /// engine (the setter clamps, the getter does not).
    pub fn current(&self) -> i32 {
        i32::from(self.max()) - i32::from(self.used as i16)
    }

    /// `(max - used) * 100 / max`, 0 when max is 0.
    pub fn percent_left(&self) -> i32 {
        let max = i32::from(self.max());
        if max == 0 {
            return 0;
        }
        (max - i32::from(self.used)) * 100 / max
    }

    /// Set the amount used, clamped to the current maximum (FIG-STAT-03).
    pub fn set_used(&mut self, used: u16) {
        self.used = used.min(self.max());
    }

    /// Keep the fraction used when the maximum moves (FIG-STAT-03, 0x006B5CD0 / 0x006B5D50): the
    /// engine reads the old maximum first, changes the attribute, re-derives the base, then sets
    /// `used = (used * new_max * 100 / old_max + 50) / 100` - rounded to the nearest. Skipped when
    /// the old maximum was 0. The engine's expression is 32-bit; the data's maxima keep the product
    /// far below that, and the wider type here only removes the overflow (SPELL-01-32).
    pub fn rescale_used(&mut self, old_max: u16) {
        if old_max == 0 {
            return;
        }
        let new_max = u64::from(self.max());
        let scaled = u64::from(self.used) * 100 * new_max / u64::from(old_max);
        let used = (scaled + 50) / 100;
        self.set_used(u16::try_from(used).unwrap_or(u16::MAX));
    }
}

/// The 17 attribute blocks, in record order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum AttributeId {
    Armor,
    Agility,
    Charisma,
    Dexterity,
    Life,
    Intelligence,
    Mana,
    Stamina,
    Strength,
    Wisdom,
    ResistFire,
    ResistIce,
    ResistMind,
    ResistBlack,
    WalkSpeed,
    FightSpeed,
    CastSpeed,
}

impl AttributeId {
    pub const ALL: [AttributeId; 17] = [
        AttributeId::Armor,
        AttributeId::Agility,
        AttributeId::Charisma,
        AttributeId::Dexterity,
        AttributeId::Life,
        AttributeId::Intelligence,
        AttributeId::Mana,
        AttributeId::Stamina,
        AttributeId::Strength,
        AttributeId::Wisdom,
        AttributeId::ResistFire,
        AttributeId::ResistIce,
        AttributeId::ResistMind,
        AttributeId::ResistBlack,
        AttributeId::WalkSpeed,
        AttributeId::FightSpeed,
        AttributeId::CastSpeed,
    ];

    /// Whether the block carries a "used" word (Life, Mana, Stamina).
    pub fn has_used(self) -> bool {
        matches!(
            self,
            AttributeId::Life | AttributeId::Mana | AttributeId::Stamina
        )
    }
}

/// All 17 blocks of one figure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Stats {
    pub armor: Attribute,
    pub agility: Attribute,
    pub charisma: Attribute,
    pub dexterity: Attribute,
    pub life: Attribute,
    pub intelligence: Attribute,
    pub mana: Attribute,
    pub stamina: Attribute,
    pub strength: Attribute,
    pub wisdom: Attribute,
    pub resist_fire: Attribute,
    pub resist_ice: Attribute,
    pub resist_mind: Attribute,
    pub resist_black: Attribute,
    pub walk_speed: Attribute,
    pub fight_speed: Attribute,
    pub cast_speed: Attribute,
}

impl Stats {
    pub fn get(&self, id: AttributeId) -> &Attribute {
        match id {
            AttributeId::Armor => &self.armor,
            AttributeId::Agility => &self.agility,
            AttributeId::Charisma => &self.charisma,
            AttributeId::Dexterity => &self.dexterity,
            AttributeId::Life => &self.life,
            AttributeId::Intelligence => &self.intelligence,
            AttributeId::Mana => &self.mana,
            AttributeId::Stamina => &self.stamina,
            AttributeId::Strength => &self.strength,
            AttributeId::Wisdom => &self.wisdom,
            AttributeId::ResistFire => &self.resist_fire,
            AttributeId::ResistIce => &self.resist_ice,
            AttributeId::ResistMind => &self.resist_mind,
            AttributeId::ResistBlack => &self.resist_black,
            AttributeId::WalkSpeed => &self.walk_speed,
            AttributeId::FightSpeed => &self.fight_speed,
            AttributeId::CastSpeed => &self.cast_speed,
        }
    }

    pub fn get_mut(&mut self, id: AttributeId) -> &mut Attribute {
        match id {
            AttributeId::Armor => &mut self.armor,
            AttributeId::Agility => &mut self.agility,
            AttributeId::Charisma => &mut self.charisma,
            AttributeId::Dexterity => &mut self.dexterity,
            AttributeId::Life => &mut self.life,
            AttributeId::Intelligence => &mut self.intelligence,
            AttributeId::Mana => &mut self.mana,
            AttributeId::Stamina => &mut self.stamina,
            AttributeId::Strength => &mut self.strength,
            AttributeId::Wisdom => &mut self.wisdom,
            AttributeId::ResistFire => &mut self.resist_fire,
            AttributeId::ResistIce => &mut self.resist_ice,
            AttributeId::ResistMind => &mut self.resist_mind,
            AttributeId::ResistBlack => &mut self.resist_black,
            AttributeId::WalkSpeed => &mut self.walk_speed,
            AttributeId::FightSpeed => &mut self.fight_speed,
            AttributeId::CastSpeed => &mut self.cast_speed,
        }
    }

    pub fn life(&self) -> &Attribute {
        &self.life
    }

    pub fn stamina(&self) -> &Attribute {
        &self.stamina
    }

    pub fn walk_speed(&self) -> &Attribute {
        &self.walk_speed
    }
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

    fn block(base: u16, equip: i16, buff: i8, used: u16) -> Attribute {
        Attribute {
            base,
            equip,
            buff,
            kind: 0,
            used,
        }
    }

    /// FIG-STAT-02 test vectors (the T-000/T-001 avatar).
    #[test]
    fn max_and_current_follow_the_engine() {
        assert_eq!(block(25, 0, 0, 0).max(), 25);
        assert_eq!(block(25, 0, 0, 10).current(), 15);
        assert_eq!(block(0, 12, 0, 0).max(), 12);
        assert_eq!(block(25, 5, 0, 0).max(), 30);
        assert_eq!(block(100, 0, -50, 0).max(), 50);
        assert_eq!(block(100, 0, 20, 0).max(), 120);
        assert_eq!(block(0, 0, 0, 0).max(), 0);
        assert_eq!(block(5, -10, 0, 0).max(), 0);
    }

    #[test]
    fn used_is_clamped_by_the_setter_only() {
        let mut life = block(15, 0, 0, 0);
        life.set_used(40);
        assert_eq!(life.used, 15);
        assert_eq!(life.current(), 0);
        assert_eq!(block(15, 0, 0, 0).percent_left(), 100);
        assert_eq!(block(0, 0, 0, 3).percent_left(), 0);
    }

    /// FIG-STAT-03: the rescale keeps the percentage, rounding to the nearest, and does nothing
    /// without an old maximum (SPELL-01-32).
    #[test]
    fn the_used_word_follows_a_new_maximum() {
        // 40 of 100 used, the maximum falls to 80: 40 * 80 * 100 / 100 = 3200, +50, /100 = 32.
        let mut life = block(100, 0, 0, 40);
        life.base = 80;
        life.rescale_used(100);
        assert_eq!(life.used, 32);
        assert_eq!(life.current(), 48);
        assert_eq!(life.percent_left(), 60);
        // Rounded to the nearest: 1 of 3 used, the maximum rises to 4 -> 1*4*100/3 = 133; (133+50)/100
        // = 1 (1.33 -> 1). 2 of 3 -> 266; (266+50)/100 = 3 (3.16 clamps to the maximum).
        let mut three = block(4, 0, 0, 1);
        three.rescale_used(3);
        assert_eq!(three.used, 1);
        let mut two = block(4, 0, 0, 2);
        two.rescale_used(3);
        assert_eq!(two.used, 3.min(two.max()));
        // No old maximum: untouched.
        let mut flat = block(0, 0, 0, 0);
        flat.rescale_used(0);
        assert_eq!(flat.used, 0);
    }
}
