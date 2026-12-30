// SPDX-License-Identifier: GPL-3.0-or-later
//! The stat tooltip of an item in the character window (`UI-01-39`): the item's own bonuses and,
//! for a piece of equipment, how they differ from the item worn in the same place.
//!
//! The order of the lines is the original's item builder's (0x009D1D30; UI-01-135 round 9): the
//! name (`(2H)` behind a two-handed weapon's), the conditions, then for a weapon its damage with
//! the wearer's own numbers in brackets, range and speed and up to three effects with their chance,
//! then the armour class, life, mana, the attributes, the resistances, the speeds and the set.
//! **Ours**: the columns, the DPS row and the comparison with the worn item (a green `+n` / red
//! `-n` against the item worn in the first matching slot), and an unmet condition in red (the
//! original prints every condition white).

use crate::tooltip::{Fact, StatRow, Tip, Tone};

/// Ticks of the attack cycle of a weapon of speed 100: the hero's melee animation is 13.00 ticks
/// at weapon speed 100 (COMBAT-01-05, T-001), so a weapon of speed `s` swings every
/// `13 * 100 / s` ticks. Draft: other animations have other lengths.
pub const BASE_CYCLE_TICKS: f32 = 13.0;
/// Ticks per second (CORE-01-01).
pub const TICKS_PER_SECOND: f32 = 10.0;

/// A weapon's row (chunk 2015) as the tooltip needs it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct WeaponStats {
    pub min: i32,
    pub max: i32,
    pub min_range: i32,
    pub max_range: i32,
    /// Speed in percent (100 = normal).
    pub speed: i32,
    /// What the wearer deals with it (0x00717050: strength and level), the numbers the original
    /// puts in brackets; `None` without a wearer.
    pub scaled: Option<(i32, i32)>,
}

/// One effect of a weapon (chunk 2014 -> its spell line): the line's name, the chance a blow sets
/// it off (0x00717F00) and what it does.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct WeaponEffect {
    pub name: String,
    /// In hundredths of a percent; `None` without a wearer.
    pub chance: Option<u32>,
    pub text: String,
}

/// One condition row of an item (chunk 2017) with its words.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Condition {
    /// The ability school, 0 for a level row.
    pub school: u8,
    pub sub: u8,
    pub level: u8,
    /// The school's name, or the word "Level".
    pub name: String,
    /// The specialisation's name, empty for the school itself.
    pub sub_name: String,
    pub met: bool,
}

/// The entries of the Conditions line (0x009DA530): `<name> <level>`, a specialisation as
/// `<school> - <specialisation> <level>`; when all three melee schools (1..=3) or all four magic
/// schools (4..=7) are asked at one level, they are the one entry `any[0]` / `any[1]`.
pub fn condition_entries(rows: &[Condition], any: &[String; 2]) -> Vec<(String, bool)> {
    let group = |school: u8| match school {
        1..=3 => Some(0usize),
        4..=7 => Some(1),
        _ => None,
    };
    // The level all schools of a group share, if every one of them is asked.
    let shared: [Option<u8>; 2] = std::array::from_fn(|g| {
        let schools = if g == 0 { 1..=3u8 } else { 4..=7u8 };
        let mut level = None;
        for school in schools {
            let asked = rows.iter().rev().find(|r| r.school == school)?.level;
            if *level.get_or_insert(asked) != asked {
                return None;
            }
        }
        level
    });
    let mut out = Vec::new();
    let mut said = [false; 2];
    for r in rows {
        let g = group(r.school).filter(|g| shared.get(*g).is_some_and(Option::is_some));
        if let Some(g) = g {
            let Some(done) = said.get_mut(g).filter(|d| !**d) else {
                continue;
            };
            *done = true;
            let met = rows.iter().any(|o| group(o.school) == Some(g) && o.met);
            let word = any.get(g).map_or("", String::as_str);
            out.push((format!("{word} {}", r.level), met));
        } else if r.sub_name.is_empty() || r.sub_name == r.name {
            out.push((format!("{} {}", r.name, r.level), r.met));
        } else {
            out.push((format!("{} - {} {}", r.name, r.sub_name, r.level), r.met));
        }
    }
    out
}

impl WeaponStats {
    /// The mean damage of a swing.
    pub fn average(&self) -> f32 {
        (self.min + self.max) as f32 / 2.0
    }

    /// Damage per second against an unarmoured target: the mean damage times the swings per
    /// second (ours, draft; no hit chance, no armour, no fight-speed term).
    pub fn dps(&self) -> f32 {
        let swings = TICKS_PER_SECOND * self.speed.max(0) as f32 / (BASE_CYCLE_TICKS * 100.0);
        self.average() * swings
    }
}

/// An item's bonuses (chunk 2004) and weapon row (chunk 2015).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ItemStats {
    pub armor: i32,
    /// Strength, Stamina, Dexterity, Agility, Intelligence, Wisdom, Charisma.
    pub stats: [i32; 7],
    pub life: i32,
    pub mana: i32,
    /// Fire, Ice, Black, Mind.
    pub resist: [i32; 4],
    /// Run, Fight, Cast.
    pub speed: [i32; 3],
    pub weapon: Option<WeaponStats>,
    /// What the item asks of its wearer (chunk 2017): the text of each row and whether the hero
    /// meets it ([`condition_entries`]).
    pub requires: Vec<(String, bool)>,
    /// Every row must be met (item flag bit 4), else one is enough (ITEM-01-5).
    pub requires_all: bool,
    /// The set the item belongs to and the effect it gives with three pieces worn (ITEM-01-6),
    /// as one line of text.
    pub set: String,
    /// A two-handed weapon (`ItemType2` 8): the name carries `(2H)`.
    pub two_handed: bool,
    /// A robe (`ItemType2` 10): it covers the legs' slot too (ITEM-01).
    pub robe: bool,
    /// A weapon's effects (chunk 2014), at most three.
    pub effects: Vec<WeaponEffect>,
}

/// The words of the table (chunk 2058).
#[derive(Clone, Debug, Default)]
pub struct TipWords {
    pub armour: String,
    pub life: String,
    pub mana: String,
    pub stats: [String; 7],
    pub resist: [String; 4],
    pub speed: [String; 3],
    /// 0x11B1 "Conditions".
    pub conditions: String,
    /// 0x1BFD "and" / 0x1994 "or".
    pub and: String,
    pub or: String,
    /// 0x11B3 "Damage", 0x11B4 "Range", 0x11B5 "Speed" of a weapon.
    pub damage: String,
    pub range: String,
    pub weapon_speed: String,
    /// 0x1996 "Effect".
    pub effect: String,
    /// 0x1C84, the label of the set's line (it carries its own colon).
    pub set: String,
}

/// Ours: the word of the damage per second.
const DPS: &str = "DPS";

fn tone_of(delta: f32) -> Tone {
    if delta > 0.0 {
        Tone::Better
    } else if delta < 0.0 {
        Tone::Worse
    } else {
        Tone::Plain
    }
}

fn whole_row(label: &str, new: i32, old: Option<i32>) -> Option<StatRow> {
    if new == 0 && old.unwrap_or(0) == 0 {
        return None;
    }
    let delta = old.map_or(0, |o| new - o);
    Some(StatRow {
        label: label.to_string(),
        value: new.to_string(),
        delta: if delta == 0 {
            String::new()
        } else {
            format!("{delta:+}")
        },
        tone: tone_of(delta as f32),
        line: None,
    })
}

fn float_row(label: &str, value: String, new: f32, old: Option<f32>) -> StatRow {
    let delta = old.map_or(0.0, |o| new - o);
    let shown = (delta * 10.0).round() / 10.0;
    StatRow {
        label: label.to_string(),
        value,
        delta: if shown == 0.0 {
            String::new()
        } else {
            format!("{shown:+.1}")
        },
        tone: tone_of(shown),
        line: None,
    }
}

/// The table rows of `item`, with the difference to `worn` when there is one.
pub fn rows(item: &ItemStats, worn: Option<&ItemStats>, words: &TipWords) -> Vec<StatRow> {
    let mut out: Vec<StatRow> = condition_row(item, words).into_iter().collect();
    if let Some(w) = item.weapon {
        let old = worn.and_then(|o| o.weapon);
        out.push(float_row(
            &words.damage,
            match w.scaled {
                Some((lo, hi)) => format!("{} ({})", span(w.min, w.max), span(lo, hi)),
                None => span(w.min, w.max),
            },
            w.average(),
            old.map(|o| o.average()),
        ));
        if w.min_range != 0 || w.max_range != 0 {
            out.push(StatRow {
                label: words.range.clone(),
                value: span(w.min_range, w.max_range),
                ..StatRow::default()
            });
        }
        let speed_delta = old.map_or(0, |o| w.speed - o.speed);
        out.push(StatRow {
            label: words.weapon_speed.clone(),
            value: format!("{}%", w.speed),
            delta: if speed_delta == 0 {
                String::new()
            } else {
                format!("{speed_delta:+}")
            },
            tone: tone_of(speed_delta as f32),
            line: None,
        });
        out.push(float_row(
            DPS,
            format!("{:.1}", w.dps()),
            w.dps(),
            old.map(|o| o.dps()),
        ));
        for e in &item.effects {
            let name = match e.chance {
                Some(c) => format!("{} ({}.{}%)", e.name, c / 100, c % 100 / 10),
                None => e.name.clone(),
            };
            out.push(StatRow::flow(Fact::grey(
                format!("{}:", words.effect),
                name,
            )));
            if !e.text.is_empty() {
                out.push(StatRow::flow(Fact::grey("", e.text.clone())));
            }
        }
    }
    let old_of = |f: &dyn Fn(&ItemStats) -> i32| worn.map(f);
    out.extend(whole_row(&words.armour, item.armor, old_of(&|o| o.armor)));
    out.extend(whole_row(&words.life, item.life, old_of(&|o| o.life)));
    out.extend(whole_row(&words.mana, item.mana, old_of(&|o| o.mana)));
    for (i, (name, value)) in words.stats.iter().zip(item.stats).enumerate() {
        let old = worn.and_then(|o| o.stats.get(i).copied());
        out.extend(whole_row(name, value, old));
    }
    for (i, (name, value)) in words.resist.iter().zip(item.resist).enumerate() {
        let old = worn.and_then(|o| o.resist.get(i).copied());
        out.extend(whole_row(name, value, old));
    }
    for (i, (name, value)) in words.speed.iter().zip(item.speed).enumerate() {
        let old = worn.and_then(|o| o.speed.get(i).copied());
        out.extend(whole_row(name, value, old));
    }
    if !item.set.is_empty() {
        out.push(StatRow::flow(Fact::gold(
            words.set.clone(),
            item.set.clone(),
        )));
    }
    out
}

/// `min-max`, or the one number both are.
fn span(min: i32, max: i32) -> String {
    if min == max {
        max.to_string()
    } else {
        format!("{min}-{max}")
    }
}

/// The Conditions line of an item (0x009D1D30's second line; also a line of the unit tips and,
/// ours, the end of a spell's tooltip): grey label, the entries joined by "or", or by "and" when
/// the item asks for all of them. An entry is red while the wearer fails the line because of it
/// (ours).
pub fn conditions(item: &ItemStats, words: &TipWords) -> Option<Fact> {
    if item.requires.is_empty() {
        return None;
    }
    let ok = !item.requires_all && item.requires.iter().any(|(_, met)| *met);
    let join = if item.requires_all {
        &words.and
    } else {
        &words.or
    };
    let mut runs = Vec::new();
    for (i, (text, met)) in item.requires.iter().enumerate() {
        if i > 0 {
            runs.push((format!(" {join} "), false));
        }
        runs.push((text.clone(), !(*met || ok)));
    }
    Some(Fact::grey_runs(format!("{}:", words.conditions), runs))
}

/// [`conditions`] as a line of the stat table.
pub fn condition_row(item: &ItemStats, words: &TipWords) -> Option<StatRow> {
    conditions(item, words).map(StatRow::flow)
}

/// The tooltip of an item: its name over the stat table.
pub fn tip(name: &str, item: &ItemStats, worn: Option<&ItemStats>, words: &TipWords) -> Tip {
    let title = if item.two_handed {
        format!("{name} (2H)")
    } else {
        name.to_string()
    };
    Tip::new(title, "").with_rows(rows(item, worn, words))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words() -> TipWords {
        TipWords {
            armour: "Armour".into(),
            life: "Life".into(),
            conditions: "Conditions".into(),
            and: "and".into(),
            or: "or".into(),
            damage: "Damage".into(),
            range: "Range".into(),
            weapon_speed: "Speed".into(),
            effect: "Effect".into(),
            set: "Part of the set:".into(),
            ..TipWords::default()
        }
    }

    #[test]
    fn dps_is_mean_damage_times_swings_per_second() {
        // 2..4 at speed 130 (the hero's dagger): 3 * 10 * 1.3 / 13 = 3.0.
        let w = WeaponStats {
            min: 2,
            max: 4,
            speed: 130,
            ..WeaponStats::default()
        };
        assert!((w.dps() - 3.0).abs() < 1e-4);
    }

    #[test]
    fn the_requirements_list_with_their_state() {
        let item = ItemStats {
            requires: vec![("Level 8".into(), true), ("Heavy Armor 4".into(), false)],
            requires_all: false,
            ..ItemStats::default()
        };
        let line = |i: &ItemStats| conditions(i, &words()).expect("a line");
        // One of the two is enough and one is met: the line is white.
        let or = line(&item);
        assert_eq!((or.label.as_str(), or.grey), ("Conditions:", true));
        assert_eq!(or.value, "Level 8 or Heavy Armor 4");
        assert!(or.runs.iter().all(|(_, red)| !red), "{:?}", or.runs);
        // Both are asked: the missing one is red, the met one is not.
        let and = line(&ItemStats {
            requires_all: true,
            ..item
        });
        assert_eq!(and.value, "Level 8 and Heavy Armor 4");
        let reds: Vec<&str> = and
            .runs
            .iter()
            .filter(|r| r.1)
            .map(|r| r.0.as_str())
            .collect();
        assert_eq!(reds, ["Heavy Armor 4"]);
        assert_eq!(conditions(&ItemStats::default(), &words()), None);
    }

    /// 0x009DA530's collapse: every school of a group at one level is one entry, a specialisation
    /// prints behind its school, a level row as "Level n".
    #[test]
    fn the_conditions_collapse_when_every_school_of_a_group_is_asked() {
        let any = ["Any Melee".to_string(), "Any Magic".to_string()];
        let c = |school: u8, sub_name: &str, level: u8, met: bool| Condition {
            school,
            sub: u8::from(!sub_name.is_empty()),
            level,
            name: if school == 0 {
                "Level".into()
            } else {
                format!("S{school}")
            },
            sub_name: sub_name.into(),
            met,
        };
        let melee = [c(1, "", 5, false), c(2, "", 5, true), c(3, "", 5, false)];
        assert_eq!(
            condition_entries(&melee, &any),
            [("Any Melee 5".to_string(), true)]
        );
        // One school at another level: every row stands for itself.
        let mixed = [c(1, "", 5, false), c(2, "", 6, true), c(3, "", 5, false)];
        assert_eq!(condition_entries(&mixed, &any).len(), 3);
        let rest = [c(0, "", 8, true), c(4, "Life", 3, false)];
        assert_eq!(
            condition_entries(&rest, &any),
            [
                ("Level 8".to_string(), true),
                ("S4 - Life 3".to_string(), false)
            ]
        );
    }

    /// The order of 0x009D1D30: conditions, the weapon's numbers and effects, armour, life, the
    /// set last; the wearer's damage in brackets, a zero range not shown.
    #[test]
    fn a_weapons_lines_stand_in_the_originals_order() {
        let item = ItemStats {
            armor: 2,
            life: 7,
            two_handed: true,
            requires: vec![("Level 8".into(), true)],
            weapon: Some(WeaponStats {
                min: 5,
                max: 9,
                min_range: 0,
                max_range: 2,
                speed: 90,
                scaled: Some((4, 8)),
            }),
            effects: vec![WeaponEffect {
                name: "Fireburst".into(),
                chance: Some(1255),
                text: "Burns.".into(),
            }],
            set: "The set".into(),
            ..ItemStats::default()
        };
        let t = tip("Greatsword", &item, None, &words());
        assert_eq!(t.title, "Greatsword (2H)");
        let said: Vec<String> = t
            .rows
            .iter()
            .map(|r| match &r.line {
                Some(f) => format!("{}|{}", f.label, f.value),
                None => format!("{}={}", r.label, r.value),
            })
            .collect();
        assert_eq!(
            said,
            [
                "Conditions:|Level 8",
                "Damage=5-9 (4-8)",
                "Range=0-2",
                "Speed=90%",
                "DPS=4.8",
                "Effect:|Fireburst (12.5%)",
                "|Burns.",
                "Armour=2",
                "Life=7",
                "Part of the set:|The set",
            ]
        );
    }

    #[test]
    fn a_better_item_shows_green_and_a_worse_one_red() {
        let a = ItemStats {
            armor: 5,
            ..ItemStats::default()
        };
        let b = ItemStats {
            armor: 3,
            life: 4,
            ..ItemStats::default()
        };
        let better = rows(&a, Some(&b), &words());
        assert_eq!(better[0].delta, "+2");
        assert_eq!(better[0].tone, Tone::Better);
        // The life row exists for the worn item only: shown as 0 and worse.
        let life = better.iter().find(|r| r.value == "0").unwrap_or(&better[0]);
        assert_eq!(life.tone, Tone::Worse);
        assert!(rows(&a, None, &words())[0].delta.is_empty());
    }
}
