// SPDX-License-Identifier: GPL-3.0-or-later
//! Who is hostile to whom, and how a figure weighs a candidate target (`SF2-WORLD-AGGRO`,
//! `SF2-RULES-B-HATE`, `SF2-RULES-C-HATE`). Pure: numbers in, a weight out; `aggro.rs` drives it
//! on the world.

use std::collections::BTreeMap;

/// The team relation value for "same side" (`SF2-WORLD-AGGRO`).
pub const RELATION_SAME: u8 = 1;
/// The team relation value for "aggressive".
pub const RELATION_HOSTILE: u8 = 255;

/// What one team feels toward another, from the map's team aggro grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    /// Value 1: the same side.
    Same,
    /// Value 0, any other value, or no entry in the grid: no relation, the figure ignores it.
    Neutral,
    /// Value 255: aggressive; a figure of the first team attacks a figure of the second.
    Hostile,
}

/// The map's team aggro grid: `(first team kind, second team kind) -> value`, as chunk `9000`
/// stores it (`SF2-MAP-TEAMS`; src: 0x007DC520, 0x007DBA80 [decomp]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TeamGrid {
    cells: BTreeMap<(u8, u8), u8>,
}

impl TeamGrid {
    /// A grid with no entries.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Set one cell (the later triple of a repeated pair wins).
    pub fn set(&mut self, first: u8, second: u8, value: u8) {
        self.cells.insert((first, second), value);
    }

    /// The stored value, if the grid has that cell.
    #[must_use]
    pub fn value(&self, first: u8, second: u8) -> Option<u8> {
        self.cells.get(&(first, second)).copied()
    }

    /// The cells in key order (for the state hash).
    pub fn cells(&self) -> impl Iterator<Item = ((u8, u8), u8)> + '_ {
        self.cells.iter().map(|(k, v)| (*k, *v))
    }

    /// The relation of `first` toward `second`. Directional: the grid is not symmetric on 110 of
    /// 4,447 shipped triples. A cell the grid lacks is [`Relation::Neutral`], except a team toward
    /// itself, which is [`Relation::Same`] (**stand-in**: the engine's reader of the map is unread,
    /// the shipped diagonal is 1).
    #[must_use]
    pub fn relation(&self, first: u8, second: u8) -> Relation {
        match self.value(first, second) {
            Some(RELATION_HOSTILE) => Relation::Hostile,
            Some(RELATION_SAME) => Relation::Same,
            Some(_) => Relation::Neutral,
            None if first == second => Relation::Same,
            None => Relation::Neutral,
        }
    }
}

/// The numbers of `base\data\ai\aicombatvalues.xml` the target choice reads
/// (`SF2-RULES-B-HATE`). The engine loads the file over its compiled defaults at start
/// (src: 0x007F6030 [decomp]), so the shipped numbers are the ones in force.
#[derive(Debug, Clone, PartialEq)]
pub struct CombatValues {
    /// `StickinessTarget`: the factor of a candidate that is not the current target.
    pub stickiness: f32,
    /// `Hearrange` (read by the engine's sound-driven wake-up; not used by the scan here).
    pub hear_range: f32,
    /// `VisrangeUnit`: the search radius of a unit's scan.
    pub vis_unit: f32,
    /// `VisrangeTower`.
    pub vis_tower: f32,
    /// `VisrangeCatapult`.
    pub vis_catapult: f32,
    /// `RankFactorMelee`.
    pub rank_melee: f32,
    /// `RankFactorRanged`.
    pub rank_ranged: f32,
    /// `RankFactorStaff`.
    pub rank_staff: f32,
    /// `RankFactorPositiveSpell`.
    pub rank_positive_spell: f32,
    /// `RankFactorNegativeSpell`.
    pub rank_negative_spell: f32,
    /// `RankFactorAgainstBuildingNotCatapult`.
    pub against_building: f32,
    /// `RankFactorCatapultAgainstUnit`.
    pub catapult_against_unit: f32,
}

impl CombatValues {
    /// The shipped `aicombatvalues.xml` (a corpus test compares it with the file).
    #[must_use]
    pub fn shipped() -> Self {
        Self {
            stickiness: 0.5,
            hear_range: 10.0,
            vis_unit: 20.0,
            vis_tower: 25.0,
            vis_catapult: 35.0,
            rank_melee: 0.49,
            rank_ranged: 0.5,
            rank_staff: 1.0,
            rank_positive_spell: 1.0,
            rank_negative_spell: 0.25,
            against_building: 0.5,
            catapult_against_unit: 0.5,
        }
    }

    /// Read the numbers out of the XML text: every `<Value Name = "number"/>` this struct holds;
    /// a name the file lacks keeps the shipped number. `None` when no value was recognised.
    #[must_use]
    pub fn parse(xml: &str) -> Option<Self> {
        let mut out = Self::shipped();
        let mut seen = 0;
        for line in xml.lines() {
            let line = line.trim();
            let Some(rest) = line.strip_prefix("<Value ") else {
                continue;
            };
            let Some((name, tail)) = rest.split_once('=') else {
                continue;
            };
            let name = name.trim();
            let Some(number) = tail
                .split('"')
                .nth(1)
                .and_then(|v| v.trim().parse::<f32>().ok())
            else {
                continue;
            };
            let slot = match name {
                "StickinessTarget" => &mut out.stickiness,
                "Hearrange" => &mut out.hear_range,
                "VisrangeUnit" => &mut out.vis_unit,
                "VisrangeTower" => &mut out.vis_tower,
                "VisrangeCatapult" => &mut out.vis_catapult,
                "RankFactorMelee" => &mut out.rank_melee,
                "RankFactorRanged" => &mut out.rank_ranged,
                "RankFactorStaff" => &mut out.rank_staff,
                "RankFactorPositiveSpell" => &mut out.rank_positive_spell,
                "RankFactorNegativeSpell" => &mut out.rank_negative_spell,
                "RankFactorAgainstBuildingNotCatapult" => &mut out.against_building,
                "RankFactorCatapultAgainstUnit" => &mut out.catapult_against_unit,
                _ => continue,
            };
            *slot = number;
            seen += 1;
        }
        (seen > 0).then_some(out)
    }

    /// The rank factor of an attack entry's kind: kinds 1, 2, 5, 6, 7 melee; 3, 4, 10 ranged; 9
    /// staff (src: 0x007FE970 [decomp]). `None` for a kind the rule does not name.
    #[must_use]
    pub fn rank_factor(&self, attack_kind: u8) -> Option<f32> {
        match attack_kind {
            1 | 2 | 5 | 6 | 7 => Some(self.rank_melee),
            3 | 4 | 10 => Some(self.rank_ranged),
            9 => Some(self.rank_staff),
            _ => None,
        }
    }
}

/// What kind of figure scans: its search radius (`SF2-RULES-C-HATE`, src: 0x007F3480,
/// 0x00800F20 [decomp]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seeker {
    /// A unit.
    Unit,
    /// A tower.
    Tower,
    /// A catapult.
    Catapult,
}

impl Seeker {
    /// The search radius in world units.
    #[must_use]
    pub fn range(self, values: &CombatValues) -> f32 {
        match self {
            Self::Unit => values.vis_unit,
            Self::Tower => values.vis_tower,
            Self::Catapult => values.vis_catapult,
        }
    }
}

/// How the target can be reached, for the distance weight.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reach {
    /// The line to the target is clear (the engine's direct-reach test, src: 0x008420D0
    /// [decomp]); `in_range` says the target is already inside the attack range.
    Direct {
        /// Inside the attack range now.
        in_range: bool,
    },
    /// No clear line.
    Indirect,
}

/// The distance weight (src: 0x007F4700 [decomp]): `0.01 / d^2` with no clear line; with one,
/// 0.1 inside the attack range and `1 / d` outside it (1.0 at `d = 0`). `d` is the planar
/// distance from the figure to the target.
#[must_use]
pub fn distance_weight(d: f32, reach: Reach) -> f32 {
    match reach {
        Reach::Direct { in_range: true } => 0.1,
        Reach::Direct { in_range: false } => {
            if d <= 0.0 {
                1.0
            } else {
                1.0 / d
            }
        }
        Reach::Indirect => {
            let d2 = d * d;
            if d2 <= 0.0 {
                // The squared distance of 0 is not defined in the rule: **stand-in**, the weight
                // of a distance of one hundredth of a unit.
                100.0
            } else {
                0.01 / d2
            }
        }
    }
}

/// What the evaluator remembers of its targets (`SF2-RULES-C-HATE`: the id triples at `+0xd4`
/// and `+0xb4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    /// The candidate is the figure's current target.
    pub is_current: bool,
    /// The candidate is the figure's previous target.
    pub is_previous: bool,
}

/// The stickiness factor (src: 0x007F3730 [decomp]): 1.0 for the current target; any other
/// candidate gets `StickinessTarget`, and one that is not the previous target either gets
/// another 0.001.
#[must_use]
pub fn stickiness(values: &CombatValues, memory: Memory) -> f32 {
    if memory.is_current {
        return 1.0;
    }
    let mut factor = values.stickiness;
    if !memory.is_previous {
        factor *= 0.001;
    }
    factor
}

/// The kind of a candidate (field `+8` of the candidate: 1 unit, 2 building).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    /// A figure.
    Unit,
    /// A building.
    Building,
}

/// The figure that weighs: its attack kind and what it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Weigher {
    /// The kind of the attack entry used (`AttackEntry::kind`).
    pub attack_kind: u8,
    /// The weigher is a catapult.
    pub catapult: bool,
    /// The weigher is a defensive structure.
    pub defensive: bool,
}

/// The class word of a candidate unit that a defensive structure discounts (2..5).
#[must_use]
pub fn defensive_unit_class(class: u16) -> bool {
    (2..=5).contains(&class)
}

/// One candidate's weight (src: 0x007FE970, 0x007F3730 [decomp]): the base weight (the distance
/// weight) times the rank factor of the attack kind, the stickiness, and the building, catapult
/// and defensive-structure factors. `class` is the candidate's class word, used only by the
/// defensive-structure factor. A kind the rank rule does not name gives 0 (no weight).
#[must_use]
pub fn candidate_weight(
    values: &CombatValues,
    who: Weigher,
    base: f32,
    memory: Memory,
    target: TargetKind,
    class: u16,
) -> f32 {
    let Some(rank) = values.rank_factor(who.attack_kind) else {
        return 0.0;
    };
    let mut weight = base * rank * stickiness(values, memory);
    match target {
        TargetKind::Building => {
            if !who.catapult {
                weight *= values.against_building;
            }
            if who.defensive {
                weight *= 0.02;
            }
        }
        TargetKind::Unit => {
            if who.catapult {
                weight *= values.catapult_against_unit;
            }
            if who.defensive && defensive_unit_class(class) {
                weight *= 0.01;
            }
        }
    }
    weight
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(TeamGrid { cells });
crate::codec::codec_struct!(CombatValues {
    stickiness,
    hear_range,
    vis_unit,
    vis_tower,
    vis_catapult,
    rank_melee,
    rank_ranged,
    rank_staff,
    rank_positive_spell,
    rank_negative_spell,
    against_building,
    catapult_against_unit,
});

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const KEEP: Memory = Memory {
        is_current: true,
        is_previous: false,
    };
    const NEW: Memory = Memory {
        is_current: false,
        is_previous: false,
    };

    #[test]
    fn the_grid_reads_255_as_hostile_1_as_same_and_the_rest_as_neutral() {
        let mut grid = TeamGrid::new();
        grid.set(4, 3, 255);
        grid.set(4, 4, 1);
        grid.set(4, 2, 0);
        assert_eq!(grid.relation(4, 3), Relation::Hostile);
        assert_eq!(
            grid.relation(3, 4),
            Relation::Neutral,
            "directional, absent"
        );
        assert_eq!(grid.relation(4, 4), Relation::Same);
        assert_eq!(grid.relation(4, 2), Relation::Neutral);
        assert_eq!(grid.relation(9, 9), Relation::Same, "a team toward itself");
        assert_eq!(grid.relation(9, 8), Relation::Neutral);
    }

    #[test]
    fn the_distance_weight_has_the_three_cases_of_the_rule() {
        assert!((distance_weight(5.0, Reach::Indirect) - 0.01 / 25.0).abs() < 1e-9);
        assert!((distance_weight(5.0, Reach::Direct { in_range: true }) - 0.1).abs() < 1e-9);
        assert!((distance_weight(5.0, Reach::Direct { in_range: false }) - 0.2).abs() < 1e-9);
        assert!((distance_weight(0.0, Reach::Direct { in_range: false }) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn rank_factors_follow_the_attack_kind() {
        let v = CombatValues::shipped();
        assert_eq!(v.rank_factor(1), Some(0.49));
        assert_eq!(v.rank_factor(7), Some(0.49));
        assert_eq!(v.rank_factor(3), Some(0.5));
        assert_eq!(v.rank_factor(10), Some(0.5));
        assert_eq!(v.rank_factor(9), Some(1.0));
        assert_eq!(v.rank_factor(8), None);
    }

    #[test]
    fn stickiness_keeps_the_current_target_and_punishes_strangers() {
        let v = CombatValues::shipped();
        assert!((stickiness(&v, KEEP) - 1.0).abs() < 1e-9);
        assert!((stickiness(&v, NEW) - 0.0005).abs() < 1e-9);
        let prev = Memory {
            is_current: false,
            is_previous: true,
        };
        assert!((stickiness(&v, prev) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn building_catapult_and_defensive_factors() {
        let v = CombatValues::shipped();
        let unit = Weigher {
            attack_kind: 1,
            catapult: false,
            defensive: false,
        };
        let against_unit = candidate_weight(&v, unit, 1.0, KEEP, TargetKind::Unit, 2);
        let against_building = candidate_weight(&v, unit, 1.0, KEEP, TargetKind::Building, 0);
        assert!((against_unit - 0.49).abs() < 1e-6);
        assert!((against_building - 0.49 * 0.5).abs() < 1e-6);
        let catapult = Weigher {
            catapult: true,
            ..unit
        };
        let c_unit = candidate_weight(&v, catapult, 1.0, KEEP, TargetKind::Unit, 2);
        let c_building = candidate_weight(&v, catapult, 1.0, KEEP, TargetKind::Building, 0);
        assert!((c_unit - 0.49 * 0.5).abs() < 1e-6);
        assert!((c_building - 0.49).abs() < 1e-6);
        let tower = Weigher {
            defensive: true,
            ..unit
        };
        let t_unit = candidate_weight(&v, tower, 1.0, KEEP, TargetKind::Unit, 3);
        let t_other = candidate_weight(&v, tower, 1.0, KEEP, TargetKind::Unit, 1);
        assert!((t_unit - 0.49 * 0.01).abs() < 1e-6);
        assert!((t_other - 0.49).abs() < 1e-6);
    }

    #[test]
    fn the_xml_text_parses_into_the_shipped_numbers() {
        let xml = "<Combat Name=\"Valid\">\n <Value StickinessTarget = \"0.5\"/>\n \
                   <Value VisrangeUnit = \"20.0\"/>\n <Value RankFactorMelee = \"0.49\"/>\n</Combat>";
        let got = CombatValues::parse(xml).unwrap();
        assert_eq!(got, CombatValues::shipped());
        let changed = CombatValues::parse("<Value VisrangeUnit = \"7.5\"/>").unwrap();
        assert!((changed.vis_unit - 7.5).abs() < 1e-9);
        assert!(CombatValues::parse("<nothing/>").is_none());
    }
}
