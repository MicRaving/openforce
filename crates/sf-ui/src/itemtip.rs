// SPDX-License-Identifier: GPL-3.0-or-later
//! The stat tooltip of an item in the character window (`UI-01-39`): the item's own bonuses and,
//! for a piece of equipment, how they differ from the item worn in the same place.
//!
//! The window sets the hint of each equipment slot through `CUiCEquipment::FDefStaticTooltip`
//! (0x009BE5B0), but that routine only picks the *slot name* (UI strings 0xD..0x13) shown over an
//! empty slot; the item text is not in it. Which stats are listed, the compare rule and the
//! colours are therefore **draft** (ours): every non-zero chunk-2004 word, the weapon row of
//! chunk 2015, and a green `+n` / red `-n` against the worn item of the first matching slot.

use crate::tooltip::{StatRow, Tip, Tone};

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
    /// Speed in percent (100 = normal).
    pub speed: i32,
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
    /// meets it. Draft wording (ours): the engine's tooltip text was not found.
    pub requires: Vec<(String, bool)>,
    /// Every row must be met (item flag bit 4), else one is enough (ITEM-01-5).
    pub requires_all: bool,
    /// The set the item belongs to and the effect it gives with three pieces worn (ITEM-01-6),
    /// as one line of text.
    pub set: String,
}

/// The words of the table: the sheet's own strings plus three that are ours.
#[derive(Clone, Debug, Default)]
pub struct TipWords {
    pub armour: String,
    pub life: String,
    pub mana: String,
    pub stats: [String; 7],
    pub resist: [String; 4],
    pub speed: [String; 3],
}

const DAMAGE: &str = "Damage";
const WEAPON_SPEED: &str = "Speed";
const DPS: &str = "DPS";
const REQUIRES: &str = "Requires";
const REQUIRES_AND: &str = "and";
const REQUIRES_OR: &str = "or";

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
    }
}

/// The table rows of `item`, with the difference to `worn` when there is one.
pub fn rows(item: &ItemStats, worn: Option<&ItemStats>, words: &TipWords) -> Vec<StatRow> {
    let mut out = Vec::new();
    if let Some(w) = item.weapon {
        let old = worn.and_then(|o| o.weapon);
        out.push(float_row(
            DAMAGE,
            format!("{}-{}", w.min, w.max),
            w.average(),
            old.map(|o| o.average()),
        ));
        let speed_delta = old.map_or(0, |o| w.speed - o.speed);
        out.push(StatRow {
            label: WEAPON_SPEED.to_string(),
            value: format!("{}%", w.speed),
            delta: if speed_delta == 0 {
                String::new()
            } else {
                format!("{speed_delta:+}")
            },
            tone: tone_of(speed_delta as f32),
        });
        out.push(float_row(
            DPS,
            format!("{:.1}", w.dps()),
            w.dps(),
            old.map(|o| o.dps()),
        ));
    }
    let old_of = |f: &dyn Fn(&ItemStats) -> i32| worn.map(f);
    out.extend(whole_row(&words.armour, item.armor, old_of(&|o| o.armor)));
    for (i, (name, value)) in words.stats.iter().zip(item.stats).enumerate() {
        let old = worn.and_then(|o| o.stats.get(i).copied());
        out.extend(whole_row(name, value, old));
    }
    out.extend(whole_row(&words.life, item.life, old_of(&|o| o.life)));
    out.extend(whole_row(&words.mana, item.mana, old_of(&|o| o.mana)));
    for (i, (name, value)) in words.resist.iter().zip(item.resist).enumerate() {
        let old = worn.and_then(|o| o.resist.get(i).copied());
        out.extend(whole_row(name, value, old));
    }
    for (i, (name, value)) in words.speed.iter().zip(item.speed).enumerate() {
        let old = worn.and_then(|o| o.speed.get(i).copied());
        out.extend(whole_row(name, value, old));
    }
    out.extend(requirement_rows(item));
    out
}

/// The rows of what an item asks of its wearer, each marked ok or no (ITEM-01-5; wording draft):
/// also the end of a spell's tooltip.
pub fn requirement_rows(item: &ItemStats) -> Vec<StatRow> {
    let mut out = Vec::new();
    for (i, (text, met)) in item.requires.iter().enumerate() {
        out.push(StatRow {
            label: if i == 0 {
                REQUIRES.to_string()
            } else if item.requires_all {
                REQUIRES_AND.to_string()
            } else {
                REQUIRES_OR.to_string()
            },
            value: text.clone(),
            delta: if *met { "ok" } else { "no" }.to_string(),
            tone: if *met { Tone::Better } else { Tone::Worse },
        });
    }
    out
}

/// The tooltip of an item: its name over the stat table.
pub fn tip(name: &str, item: &ItemStats, worn: Option<&ItemStats>, words: &TipWords) -> Tip {
    Tip::new(name, item.set.clone()).with_rows(rows(item, worn, words))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words() -> TipWords {
        TipWords {
            armour: "Armour".into(),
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
        let r = rows(&item, None, &words());
        assert_eq!(r.len(), 2);
        assert_eq!((r[0].label.as_str(), r[0].tone), ("Requires", Tone::Better));
        assert_eq!(
            (r[1].label.as_str(), r[1].tone, r[1].delta.as_str()),
            ("or", Tone::Worse, "no")
        );
        let all = ItemStats {
            requires_all: true,
            ..item
        };
        assert_eq!(rows(&all, None, &words())[1].label, "and");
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
