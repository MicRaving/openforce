// SPDX-License-Identifier: GPL-3.0-or-later
//! The spell tooltip (`UI-01-44`): the name with its level, the mana usage, the casting and
//! recast times, the range and the description with the spell's values filled in.
//!
//! Layout (exact, `Screenshots/spelltooltip_original.png`; builder at `0x009D8180`): the header
//! is the line's name and the word "Level" with the spell's level; then one row each of
//! "Mana Usage", "Casting Time", "Recast Time" and "Range" (UI strings 0x19E1, 0x11C2, 0x11C3,
//! 0x11C4), times in seconds with one decimal, the range as `min-max`; then the description
//! (a UI string whose `{[k]}` marks are the spell's parameters). The mark syntax is read off the
//! strings themselves: `{[0]}`, `{[0]:3,1}` (the value divided by 10^3, one decimal),
//! `{[0]*[1]:3,1}`, `{[0]+2}`, `{[1]/60:3,1}`; a leading `#SPELLREF(n)` is an engine mark and is
//! not shown.

use crate::text::UiStrings;
use crate::tooltip::Tip;

/// The fixed words of the spell tooltip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpellWords {
    pub level: String,
    pub mana: String,
    pub cast: String,
    pub recast: String,
    pub range: String,
}

impl Default for SpellWords {
    fn default() -> Self {
        let s = |t: &str| t.to_string();
        Self {
            level: s("Level"),
            mana: s("Mana Usage"),
            cast: s("Casting Time"),
            recast: s("Recast Time"),
            range: s("Range"),
        }
    }
}

impl SpellWords {
    /// The words of the install's language.
    pub fn from_strings(strings: &UiStrings) -> Self {
        let d = Self::default();
        let get = |id: u16, fallback: String| strings.resolve(id).map_or(fallback, str::to_string);
        Self {
            level: get(0x1149, d.level),
            mana: get(0x19e1, d.mana),
            cast: get(0x11c2, d.cast),
            recast: get(0x11c3, d.recast),
            range: get(0x11c4, d.range),
        }
    }
}

/// What a spell tooltip shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpellFacts {
    pub name: String,
    pub level: u8,
    pub mana: u16,
    pub cast_ms: u32,
    pub recast_ms: u32,
    pub min_range: u16,
    pub max_range: u16,
    /// The description template (a UI string).
    pub description: String,
    pub params: [u32; 10],
}

/// The spell a description's `#SPELLREF(k)` mark refers to: the mark names the parameter that
/// holds a **spell id**, not a magnitude (0x009DAFE0 parses the index; 0x009D7C20 reads
/// `params[n]` as the id and formats the referenced spell's own line text with the referenced
/// spell's own parameters, 0x0066dc40/0x0066e2d0). The aura lines use it: "Consumes {[8]} mana
/// per {[0]:3,1} seconds" plus the base effect's numbers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpellReferenced {
    pub name: String,
    pub description: String,
    pub params: [u32; 10],
}

/// The parameter index a leading `#SPELLREF(n)` mark names, when the template starts with one.
pub fn reference_index(description: &str) -> Option<usize> {
    let rest = description.strip_prefix("#SPELLREF(")?;
    let (index, rest) = rest.split_once(')')?;
    if !rest.len() < description.len() {
        return None;
    }
    index.trim().parse().ok()
}

/// Milliseconds as seconds with one decimal (`1000` is `1.0`).
fn seconds(ms: u32) -> String {
    format!("{}.{}", ms / 1000, ms % 1000 / 100)
}

/// Fill the `{[k]...}` marks of `template` with `params`.
pub fn fill(template: &str, params: &[u32]) -> String {
    let template = match template.strip_prefix("#SPELLREF(") {
        Some(rest) => rest.split_once(')').map_or(template, |(_, r)| r),
        None => template,
    };
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find("{[") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        out.push_str(&evaluate(&after[..end], params));
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    plain(&out)
}

/// A game string as plain text: the text renderer's `%` markup (UI-01-223, 0x00B00110 and
/// 0x005A2310). `%c` and six hex digits sets a colour and `%d` restores it (both dropped here,
/// a plain tip has one colour); `%` before any other character draws that character, so the
/// data's `50%%% damage` reads `50% damage`; a `%` that ends the text draws nothing.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('c' | 'C') => {
                for _ in 0..6 {
                    chars.next();
                }
            }
            Some('d' | 'D') | None => {}
            Some(other) => out.push(other),
        }
    }
    out
}

/// One mark's inside (`[0]*[1]:3,1`): the expression and the optional `divisor-digits,decimals`.
fn evaluate(mark: &str, params: &[u32]) -> String {
    let (expr, format) = match mark.split_once(':') {
        Some((e, f)) => (e, Some(f)),
        None => (mark, None),
    };
    let mut value = 0.0f64;
    let mut op = '+';
    let mut chars = expr.chars().peekable();
    while let Some(c) = chars.next() {
        let operand = match c {
            '[' => {
                let mut n = String::new();
                for d in chars.by_ref() {
                    if d == ']' {
                        break;
                    }
                    n.push(d);
                }
                n.parse::<usize>()
                    .ok()
                    .and_then(|i| params.get(i))
                    .map(|p| f64::from(*p))
            }
            '0'..='9' => {
                let mut n = c.to_string();
                while let Some(d) = chars.next_if(char::is_ascii_digit) {
                    n.push(d);
                }
                n.parse::<f64>().ok()
            }
            '*' | '/' | '+' | '-' => {
                op = c;
                continue;
            }
            _ => continue,
        };
        let Some(v) = operand else {
            return String::new();
        };
        value = match op {
            '*' => value * v,
            '/' if v != 0.0 => value / v,
            '-' => value - v,
            _ => value + v,
        };
    }
    match format.and_then(|f| f.split_once(',')) {
        Some((digits, decimals)) => {
            let shift = digits.parse::<i32>().unwrap_or(0);
            let decimals = decimals.parse::<usize>().unwrap_or(0);
            format!("{:.*}", decimals, value / 10f64.powi(shift))
        }
        None => format!("{}", value.round()),
    }
}

/// The tooltip of a spell.
pub fn spell_tip(words: &SpellWords, facts: &SpellFacts) -> Tip {
    spell_tip_with(words, facts, None)
}

/// The tooltip of a spell whose description may start with `#SPELLREF(k)`: the mark's parameter
/// is a spell id, and the referenced spell's line text (filled with the **referenced** spell's
/// parameters, 0x009D7C20) is appended in the engine's parentheses. Without a reference the mark
/// is dropped as before (the local text keeps this spell's parameters).
pub fn spell_tip_with(
    words: &SpellWords,
    facts: &SpellFacts,
    reference: Option<&SpellReferenced>,
) -> Tip {
    let title = if facts.level > 0 {
        format!("{} {} {}", facts.name, words.level, facts.level)
    } else {
        facts.name.clone()
    };
    let range = if facts.min_range == 0 || facts.min_range == facts.max_range {
        facts.max_range.to_string()
    } else {
        format!("{}-{}", facts.min_range, facts.max_range)
    };
    let mut body = format!(
        "{}: {}\n{}: {}\n{}: {}\n{}: {}",
        words.mana,
        facts.mana,
        words.cast,
        seconds(facts.cast_ms),
        words.recast,
        seconds(facts.recast_ms),
        words.range,
        range
    );
    let description = fill(&facts.description, &facts.params);
    if !description.is_empty() {
        body.push('\n');
        body.push_str(&description);
    }
    // The referenced line's own text with its own parameters (0x009D7C20's tail). The engine
    // wraps it in "(%s%s%d)" - the parenthesis is read, the two strings and the number it puts
    // before them are not, so only the referenced text is added (UI-01-44 open note).
    if let Some(r) = reference.filter(|_| reference_index(&facts.description).is_some()) {
        let text = fill(&r.description, &r.params);
        if !text.trim().is_empty() {
            body.push(' ');
            body.push_str(&format!("({text})"));
        }
    }
    Tip::new(title, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_are_filled_with_the_parameters() {
        let p = [10, 4000, 3, 0, 0, 0, 0, 0, 15, 0];
        assert_eq!(
            fill("Target unit takes {[0]} damage.", &p),
            "Target unit takes 10 damage."
        );
        assert_eq!(
            fill("frozen for {[1]:3,1} seconds", &p),
            "frozen for 4.0 seconds"
        );
        assert_eq!(fill("hypnotized {[1]*[2]:3,1} s", &p), "hypnotized 12.0 s");
        assert_eq!(
            fill("#SPELLREF(6)Aura {[8]} mana {[0]+2}", &p),
            "Aura 15 mana 12"
        );
        assert_eq!(fill("no marks", &p), "no marks");
        assert_eq!(fill("loses {[0]}%% agility", &p), "loses 10% agility");
        // The shipped spell descriptions' own spelling: one percent sign is drawn, not two.
        assert_eq!(fill("loses {[0]}%%% agility.", &p), "loses 10% agility.");
        assert_eq!(fill("heals {[0]}%%%.", &p), "heals 10%.");
        // Any other character behind a `%` is drawn alone, a colour run is dropped.
        assert_eq!(plain("a %cffa0ffb%d c% d %"), "a b c d ");
    }

    #[test]
    fn the_pain_tooltip_reads_like_the_original() {
        let tip = spell_tip(
            &SpellWords::default(),
            &SpellFacts {
                name: "Pain".into(),
                level: 1,
                mana: 15,
                cast_ms: 1000,
                recast_ms: 2000,
                min_range: 1,
                max_range: 15,
                description: "Target unit takes {[0]} damage.".into(),
                params: [10, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            },
        );
        assert_eq!(tip.title, "Pain Level 1");
        assert_eq!(
            tip.body,
            "Mana Usage: 15\nCasting Time: 1.0\nRecast Time: 2.0\nRange: 1-15\nTarget unit takes 10 damage."
        );
    }

    #[test]
    fn an_aura_line_shows_its_effects_own_numbers_not_its_parameter_six() {
        // #SPELLREF(6): params[6] is the base spell's id (0x009DAFE0), and 0x009D7C20 appends the
        // base spell's line text filled with the base spell's own parameters. The aura's local
        // text keeps its own {[0]} (the interval) and {[8]} (the mana per interval).
        let facts = SpellFacts {
            name: "Aura of Weakness".into(),
            level: 2,
            mana: 20,
            cast_ms: 1000,
            recast_ms: 1000,
            min_range: 0,
            max_range: 0,
            description:
                "#SPELLREF(6)Aura weakens enemies. Consumes {[8]} mana per {[0]:3,1} seconds."
                    .into(),
            params: [4000, 0, 0, 0, 0, 0, 1586, 0, 8, 0],
        };
        let base = SpellReferenced {
            name: "Pain".into(),
            description: "Target unit takes {[0]} damage.".into(),
            params: [10, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        };
        assert_eq!(reference_index(&facts.description), Some(6));
        let tip = spell_tip_with(&SpellWords::default(), &facts, Some(&base));
        assert!(
            tip.body.ends_with(
                "Aura weakens enemies. Consumes 8 mana per 4.0 seconds. (Target unit takes 10 damage.)"
            ),
            "{}",
            tip.body
        );
        // Without the marker there is no reference, and without the reference the mark is dropped
        // as before.
        assert_eq!(reference_index("Consumes {[8]} mana"), None);
        assert_eq!(
            spell_tip(&SpellWords::default(), &facts).body,
            tip.body.replace(" (Target unit takes 10 damage.)", "")
        );
    }
}
