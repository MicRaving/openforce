// SPDX-License-Identifier: GPL-3.0-or-later
//! A figure's RPG numbers: level, health, mana, armour, statuses and the ability-driven
//! modifiers (`SF2-RULES-B-UNITINIT`, `SF2-RULES-A-APPLY`, `SF2-RULES-A-ARMOUR`,
//! `SF2-RULES-A-REGEN`), and the table of ability rows they come from (`abilityparameters.xml`,
//! `SF2-RULES-A-HOOKS`).

use std::collections::{BTreeMap, BTreeSet};

use sf2_data::UnitBase;

use crate::combat::Hook;
use crate::spellmem::SpellMemory;

/// Status id that clamps a hero-class victim at 1 HP (`SF2-RULES-A-APPLY`, flag `0x5a`).
pub const STATUS_INVULNERABLE: u16 = 0x5a;
/// The two statuses that make an attacker's hit chance 50 instead of 100 (`SF2-RULES-A-HIT`).
pub const STATUSES_HALVED_HIT: [u16; 2] = [0xd7, 0x124];

/// The unit of an ability row's `value` when it enters a multiplier: a percentage.
///
/// `SF2-RULES-A-HOOKS` states it for `EffectBonus` (`x (1 + value/100)`); the regeneration,
/// resistance and damage-gain rows are read with the same unit because their values run 2..1000
/// and are added into `(1 + sum)` factors. Not read in a body for those three (`conf: low`).
pub const PERCENT: f32 = 0.01;

/// What a figure is, for the rules that branch on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FigureClass {
    /// The figure class whose pools scale with level (`SF2-RULES-B-UNITINIT`: class field 2).
    ClassTwo,
    /// A hero or avatar: base pools are the record's own numbers; the invulnerable clamp and the
    /// mana-regen share of maximum mana apply (`SF2-RULES-A-APPLY`, `SF2-RULES-A-REGEN`).
    Hero,
    /// Anything else: the record's own numbers, no hero rules.
    Other,
}

impl FigureClass {
    /// The class of a figure built from a unit record of `category` (1 NPC, 2 RTS, 3 hero,
    /// 4 avatar).
    ///
    /// The class field the spawn rule tests (`figure + 0xd8`) **is** the unit id's category word:
    /// the figure constructor reads the `CResUnitID` pair (id, category) into `figure + 0xd4` and
    /// `figure + 0xd8` and branches on that category (`src: 0x00813140 [decomp]`, the unit-id
    /// reader `src: 0x007197C0`), and the stats initialiser tests the same field for 2
    /// (`src: 0x00810540 [decomp]`, `src: 0x008102D0`). So class two is category 2, the RTS
    /// table (`UnitGetRTS`, `src: 0x006F21B0`): RTS units take `level x health` and
    /// `sqrt(level) x mana`; NPC units (category 1) take the record's own numbers. Heroes and
    /// avatars (3, 4) are not class two (`SF2-RULES-B-HERO`). An earlier reading counted category
    /// 1 as class two as well (`conf: low`); the constructor's branch settles it (`SF2-WORLD-LOAD`).
    #[must_use]
    pub fn of_category(category: u32) -> Self {
        match category {
            2 => Self::ClassTwo,
            3 | 4 => Self::Hero,
            _ => Self::Other,
        }
    }
}

/// One pool: `max = base + bonus + bonus2`, floored at 0 (`SF2-RULES-A-APPLY`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aspect {
    /// The base set at figure init.
    pub base: f32,
    /// The first bonus summand (abilities, equipment).
    pub bonus: f32,
    /// The second bonus summand.
    pub bonus2: f32,
}

impl Aspect {
    /// A pool with only a base.
    #[must_use]
    pub fn new(base: f32) -> Self {
        Self {
            base,
            bonus: 0.0,
            bonus2: 0.0,
        }
    }

    /// The maximum: the sum of the three, floored at 0.
    #[must_use]
    pub fn max(&self) -> f32 {
        (self.base + self.bonus + self.bonus2).max(0.0)
    }
}

/// A figure's RPG state.
#[derive(Debug, Clone, PartialEq)]
pub struct FigureStats {
    /// The figure's level (ushort at figure +0xca, `SF2-RULES-B-LEVEL`).
    pub level: u16,
    /// The figure's class.
    pub class: FigureClass,
    /// Is the figure of player class (field +0x8 equal 1)? Only those pay mana for a spell
    /// (`SF2-RULES-B-PAY` step 3).
    ///
    /// The pay routine `0x0081C2F0` tests the figure's `+0x8` word for 1; that word's writer was
    /// not found (the entity constructor `0x007EE000` zeroes it). The port therefore takes the
    /// figure class the same routine tests at `+0xDC`: a hero's figure (2) and the avatar's (3)
    /// pay, the NPC and RTS classes (4, 6) do not (`src: 0x00813140 [decomp]`), which is the
    /// table `SF2-RULES-B-PAY` states.
    pub player_class: bool,
    /// Does the caster link report a free-cast condition (`SF2-RULES-B-PAY` step 3)?
    pub free_cast: bool,
    /// Is the figure in the player's party? Selects the difficulty multipliers
    /// (`SF2-RULES-A-DIFF`).
    pub party: bool,
    /// The health pool.
    pub health_aspect: Aspect,
    /// The mana pool.
    pub mana_aspect: Aspect,
    /// Current health, `0..=max`.
    pub health: f32,
    /// Current mana, `0..=max`.
    pub mana: f32,
    /// The armour aspect's value (`level x record armour`, `SF2-RULES-B-UNITINIT`).
    pub armour: f32,
    /// Sum of the armour-pierce modifiers, as a fraction (`SF2-RULES-A-ARMOUR`).
    pub armour_pierce: f32,
    /// Status ids on the figure.
    pub statuses: BTreeSet<u16>,
    /// Sum of the health-regeneration ability modifiers (`SF2-RULES-A-REGEN`).
    pub health_regen_mod: f32,
    /// Sum of the mana-regeneration ability modifiers.
    pub mana_regen_mod: f32,
    /// The mana regeneration factor (`ManaRegenFactor`, 1.0 unless a spell effect lowers it).
    pub mana_regen_factor: f32,
    /// Health regeneration is off while this counter is non-zero (`SF2-RULES-A-REGEN`).
    pub regen_block: u32,
    /// A hero or pet held back below its master's level does not regenerate health
    /// (`SF2-RULES-A-REGEN`); the caller decides, the comparison is not modelled.
    pub regen_held: bool,
    /// Hooks the figure applies when it is the attacker (`SF2-RULES-A-HOOKS`, virtual `0x34`).
    pub attacker_hooks: Vec<Hook>,
    /// Hooks the figure applies when it is the victim (virtual `0x10`).
    pub victim_hooks: Vec<Hook>,
    /// The target categories the figure belongs to (`DamageGain` rows match these).
    pub categories: BTreeSet<String>,
    /// The figure's spell memory (aspect id `0x14`, `SF2-RULES-B-PAY`).
    pub spells: SpellMemory,
    /// The sum of the active cooldown modifiers (`SF2-SPELLS-MEM-C-COOLDOWN`); which effects
    /// register one is open, so nothing writes it yet.
    pub cooldown_modifier: f32,
}

impl FigureStats {
    /// Stats at spawn from the three record numbers and the level (`SF2-RULES-B-UNITINIT`):
    /// armour = `level x armour`; for [`FigureClass::ClassTwo`] health = `level x health` and
    /// mana = `sqrt(level) x mana`, otherwise the record's own `health` and `mana`. The figure
    /// starts at full health and mana (the starting values are not read; stand-in). A hero or
    /// avatar is of player class and pays mana for its spells (`SF2-RULES-B-PAY`).
    #[must_use]
    pub fn from_values(
        health: u16,
        mana: u16,
        armour: u16,
        level: u16,
        class: FigureClass,
    ) -> Self {
        let lv = f32::from(level);
        let (health_base, mana_base) = if class == FigureClass::ClassTwo {
            (lv * f32::from(health), lv.sqrt() * f32::from(mana))
        } else {
            (f32::from(health), f32::from(mana))
        };
        let health_aspect = Aspect::new(health_base);
        let mana_aspect = Aspect::new(mana_base);
        Self {
            level,
            class,
            player_class: class == FigureClass::Hero,
            free_cast: false,
            party: false,
            health: health_aspect.max(),
            mana: mana_aspect.max(),
            health_aspect,
            mana_aspect,
            armour: lv * f32::from(armour),
            armour_pierce: 0.0,
            statuses: BTreeSet::new(),
            health_regen_mod: 0.0,
            mana_regen_mod: 0.0,
            mana_regen_factor: 1.0,
            regen_block: 0,
            regen_held: false,
            attacker_hooks: Vec::new(),
            victim_hooks: Vec::new(),
            categories: BTreeSet::new(),
            spells: SpellMemory::default(),
            cooldown_modifier: 0.0,
        }
    }

    /// Stats from a unit record's shared head; `None` when the record lacks the numbers. The
    /// class comes from the record's category ([`FigureClass::of_category`]).
    #[must_use]
    pub fn from_unit(base: &UnitBase<'_>, level: u16) -> Option<Self> {
        let class = FigureClass::of_category(base.category()?);
        Some(Self::from_values(
            base.health()?,
            base.mana()?,
            base.armor_class()?,
            level,
            class,
        ))
    }

    /// Maximum health.
    #[must_use]
    pub fn max_health(&self) -> f32 {
        self.health_aspect.max()
    }

    /// Maximum mana.
    #[must_use]
    pub fn max_mana(&self) -> f32 {
        self.mana_aspect.max()
    }

    /// Is the figure still alive (health above 0)?
    #[must_use]
    pub fn is_alive(&self) -> bool {
        self.health > 0.0
    }

    /// The health change function: `health + delta` clamped to `0..=max`
    /// (`SF2-RULES-A-APPLY`). A hero-class figure under [`STATUS_INVULNERABLE`] is not taken
    /// below 1 HP by a loss. Returns the signed change actually made.
    pub fn change_health(&mut self, delta: f32) -> f32 {
        let before = self.health;
        let mut after = (before + delta).clamp(0.0, self.max_health());
        if delta < 0.0
            && self.class == FigureClass::Hero
            && self.statuses.contains(&STATUS_INVULNERABLE)
        {
            after = after.max(1.0_f32.min(before));
        }
        self.health = after;
        after - before
    }

    /// The mana change function: `mana + delta` clamped to `0..=max`. Returns the change made.
    pub fn change_mana(&mut self, delta: f32) -> f32 {
        let before = self.mana;
        self.mana = (before + delta).clamp(0.0, self.max_mana());
        self.mana - before
    }

    /// Give the figure one ability row set: regeneration and armour pierce fold into the sums,
    /// resistance rows become victim hooks, effect-bonus and damage-gain rows attacker hooks
    /// (`SF2-RULES-A-HOOKS`, `SF2-RULES-A-REGEN`, `SF2-RULES-A-ARMOUR`).
    pub fn grant_ability(&mut self, table: &AbilityTable, ability: u32) {
        if let Some((mana, health)) = table.regeneration(ability) {
            self.mana_regen_mod += mana * PERCENT;
            self.health_regen_mod += health * PERCENT;
        }
        if let Some((kind, value)) = table.effect_bonus(ability) {
            if kind == "ARMORPIERCE" {
                self.armour_pierce += value * PERCENT;
            } else {
                self.attacker_hooks.push(Hook::EffectBonus {
                    bonus: kind.to_owned(),
                    pct: value,
                });
            }
        }
        if let Some((kind, value)) = table.resistance(ability) {
            self.victim_hooks.push(Hook::Reduce {
                kind: kind.to_owned(),
                fraction: value * PERCENT,
            });
        }
        if let Some((category, value)) = table.damage_gain(ability) {
            self.attacker_hooks.push(Hook::DamageGain {
                category: category.to_owned(),
                pct: value,
            });
        }
    }

    /// A digest of the state a step can change, for the world's state hash.
    #[must_use]
    pub fn digest(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325_u64;
        let mut put = |v: u64| {
            for b in v.to_le_bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        put(u64::from(self.level));
        put(u64::from(self.health.to_bits()));
        put(u64::from(self.mana.to_bits()));
        put(u64::from(self.armour.to_bits()));
        put(u64::from(self.regen_block));
        for status in &self.statuses {
            put(u64::from(*status));
        }
        put(self.spells.digest());
        put(u64::from(self.cooldown_modifier.to_bits()));
        h
    }
}

/// One row of `abilityparameters.xml`: its section element and attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AbilityRow {
    /// The enclosing element (`AbilityRegeneration`, `AbilityEffectbonus`, ...).
    pub section: String,
    /// The `abilityid` attribute.
    pub id: u32,
    /// Every attribute of the row except `abilityid`, by name.
    pub attrs: BTreeMap<String, String>,
}

/// The ability rows of `abilityparameters.xml`, base first and each add-on's file layered over it
/// (a row of the same section and id is replaced).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AbilityTable {
    rows: BTreeMap<(String, u32), AbilityRow>,
}

impl AbilityTable {
    /// Parse one file's text and layer its rows over the table.
    pub fn add_xml(&mut self, text: &str) {
        let mut section = String::new();
        let mut rest = text;
        while let Some(open) = rest.find('<') {
            let after = rest.get(open + 1..).unwrap_or("");
            if let Some(body) = after.strip_prefix("!--") {
                rest = body
                    .find("-->")
                    .map_or("", |end| body.get(end + 3..).unwrap_or(""));
                continue;
            }
            let Some(close) = after.find('>') else { break };
            let tag = after.get(..close).unwrap_or("");
            rest = after.get(close + 1..).unwrap_or("");
            if tag.starts_with(['/', '?', '!']) {
                continue;
            }
            let tag = tag.trim_end_matches('/').trim();
            let name_end = tag.find(char::is_whitespace).unwrap_or(tag.len());
            let name = tag.get(..name_end).unwrap_or("");
            let attrs = parse_attrs(tag.get(name_end..).unwrap_or(""));
            if let Some(id) = attrs.get("abilityid").and_then(|v| v.parse::<u32>().ok()) {
                let mut attrs = attrs;
                attrs.remove("abilityid");
                self.rows.insert(
                    (section.clone(), id),
                    AbilityRow {
                        section: section.clone(),
                        id,
                        attrs,
                    },
                );
            } else if name.starts_with("Ability") && attrs.is_empty() {
                name.clone_into(&mut section);
            }
        }
    }

    /// Read `base`, then `addon1` and `addon2` `data/abilityparameters.xml` from a mount.
    #[must_use]
    pub fn from_mount(mount: &sf2_pak::Mount) -> Self {
        let mut table = Self::default();
        for layer in ["base", "addon1", "addon2"] {
            let want = format!("{layer}/data/abilityparameters.xml");
            let key = mount
                .keys()
                .into_iter()
                .find(|k| k.replace('\\', "/").to_ascii_lowercase() == want)
                .map(str::to_owned);
            if let Some(bytes) = key.and_then(|k| mount.read(&k).ok()) {
                table.add_xml(&String::from_utf8_lossy(&bytes));
            }
        }
        table
    }

    /// Every row, section then id order.
    pub fn rows(&self) -> impl Iterator<Item = &AbilityRow> {
        self.rows.values()
    }

    /// How many rows the table holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Is the table empty?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    fn row(&self, section: &str, id: u32) -> Option<&AbilityRow> {
        self.rows.get(&(section.to_owned(), id))
    }

    fn number(row: &AbilityRow, key: &str) -> Option<f32> {
        row.attrs.get(key)?.trim().parse().ok()
    }

    /// `(ManaValue, HealthValue)` of a regeneration ability.
    #[must_use]
    pub fn regeneration(&self, id: u32) -> Option<(f32, f32)> {
        let row = self.row("AbilityRegeneration", id)?;
        Some((
            Self::number(row, "ManaValue")?,
            Self::number(row, "HealthValue")?,
        ))
    }

    /// `(BonusType, value)` of an effect-bonus ability.
    #[must_use]
    pub fn effect_bonus(&self, id: u32) -> Option<(&str, f32)> {
        let row = self.row("AbilityEffectbonus", id)?;
        Some((
            row.attrs.get("BonusType")?.as_str(),
            Self::number(row, "value")?,
        ))
    }

    /// `(ResistanceType, value)` of a resistance ability.
    #[must_use]
    pub fn resistance(&self, id: u32) -> Option<(&str, f32)> {
        let row = self.row("AbilityResistance", id)?;
        Some((
            row.attrs.get("ResistanceType")?.as_str(),
            Self::number(row, "value")?,
        ))
    }

    /// `(DamagegainType, value)` of a damage-gain ability.
    #[must_use]
    pub fn damage_gain(&self, id: u32) -> Option<(&str, f32)> {
        let row = self.row("AbilityDamagegain", id)?;
        Some((
            row.attrs.get("DamagegainType")?.as_str(),
            Self::number(row, "value")?,
        ))
    }

    /// `(ManaValue, HealthValue, permanent)` of a kill-result ability (events, not applied here).
    #[must_use]
    pub fn kill_result(&self, id: u32) -> Option<(f32, f32, bool)> {
        let row = self.row("AbilityKillResult", id)?;
        Some((
            Self::number(row, "ManaValue")?,
            Self::number(row, "HealthValue")?,
            row.attrs.get("type").is_some_and(|t| t == "PERMANENT"),
        ))
    }
}

fn parse_attrs(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut rest = text;
    while let Some(eq) = rest.find('=') {
        let key = rest.get(..eq).unwrap_or("").trim().to_owned();
        let after = rest.get(eq + 1..).unwrap_or("").trim_start();
        let Some(quoted) = after.strip_prefix('"') else {
            break;
        };
        let Some(end) = quoted.find('"') else { break };
        out.insert(key, quoted.get(..end).unwrap_or("").to_owned());
        rest = quoted.get(end + 1..).unwrap_or("");
    }
    out
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_enum!(FigureClass { 0 => ClassTwo {}, 1 => Hero {}, 2 => Other {} });
crate::codec::codec_struct!(Aspect {
    base,
    bonus,
    bonus2
});
crate::codec::codec_struct!(FigureStats {
    level,
    class,
    player_class,
    free_cast,
    party,
    health_aspect,
    mana_aspect,
    health,
    mana,
    armour,
    armour_pierce,
    statuses,
    health_regen_mod,
    mana_regen_mod,
    mana_regen_factor,
    regen_block,
    regen_held,
    attacker_hooks,
    victim_hooks,
    categories,
    spells,
    cooldown_modifier,
});

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn class_two_pools_scale_with_level() {
        // SF2-RULES-B-UNITINIT: class 2 -> health = level x hp, mana = sqrt(level) x mana.
        let s = FigureStats::from_values(180, 60, 8, 4, FigureClass::ClassTwo);
        assert_eq!(s.max_health(), 720.0);
        assert_eq!(s.max_mana(), 120.0);
        assert_eq!(s.armour, 32.0);
        let hero = FigureStats::from_values(180, 60, 8, 4, FigureClass::Hero);
        assert_eq!(hero.max_health(), 180.0);
        assert_eq!(hero.max_mana(), 60.0);
        assert_eq!(hero.armour, 32.0);
    }

    #[test]
    fn max_is_base_plus_bonuses_floored_at_zero() {
        let a = Aspect {
            base: 10.0,
            bonus: -30.0,
            bonus2: 5.0,
        };
        assert_eq!(a.max(), 0.0);
        let b = Aspect {
            base: 10.0,
            bonus: 3.0,
            bonus2: 2.0,
        };
        assert_eq!(b.max(), 15.0);
    }

    #[test]
    fn health_change_clamps_and_invulnerable_hero_stays_at_one() {
        let mut s = FigureStats::from_values(100, 0, 0, 1, FigureClass::Other);
        assert_eq!(s.change_health(-30.0), -30.0);
        assert_eq!(s.health, 70.0);
        assert_eq!(s.change_health(500.0), 30.0);
        assert_eq!(s.health, 100.0);
        s.change_health(-500.0);
        assert_eq!(s.health, 0.0);
        assert!(!s.is_alive());
        let mut hero = FigureStats::from_values(100, 0, 0, 1, FigureClass::Hero);
        hero.statuses.insert(STATUS_INVULNERABLE);
        hero.change_health(-500.0);
        assert_eq!(hero.health, 1.0);
        let mut npc = FigureStats::from_values(100, 0, 0, 1, FigureClass::Other);
        npc.statuses.insert(STATUS_INVULNERABLE);
        npc.change_health(-500.0);
        assert_eq!(npc.health, 0.0, "only hero class is protected");
    }

    #[test]
    fn the_ability_table_reads_rows_and_layers_an_addon() {
        let mut t = AbilityTable::default();
        t.add_xml(
            "<?xml version=\"1.0\"?><parameters><AbilityRegeneration>\
             <RegenerationParameter abilityid=\"186\" ManaValue=\"0\" HealthValue=\"4\" />\
             </AbilityRegeneration><!-- c --><AbilityEffectbonus>\
             <Effectbonus abilityid=\"475\" BonusType=\"ARMORPIERCE\" value=\"5\" />\
             </AbilityEffectbonus></parameters>",
        );
        assert_eq!(t.regeneration(186), Some((0.0, 4.0)));
        assert_eq!(t.effect_bonus(475), Some(("ARMORPIERCE", 5.0)));
        t.add_xml(
            "<AbilityRegeneration><RegenerationParameter abilityid=\"186\" ManaValue=\"1\" HealthValue=\"9\"/></AbilityRegeneration>",
        );
        assert_eq!(t.regeneration(186), Some((1.0, 9.0)));
        let mut s = FigureStats::from_values(100, 100, 0, 1, FigureClass::Other);
        s.grant_ability(&t, 186);
        s.grant_ability(&t, 475);
        assert!((s.health_regen_mod - 0.09).abs() < 1e-6);
        assert!((s.armour_pierce - 0.05).abs() < 1e-6);
    }
}
