// SPDX-License-Identifier: GPL-3.0-or-later
//! The simple view of a row (round 70, owner row 2: "the data editor is incredibly complicated
//! for unexperienced users"): which fields a newcomer sees, how they are grouped, what unit and
//! range each shows, and the cross-table search.
//!
//! Nothing here changes the data or the formats; it only decides what the grid shows by default.
//! A field is **simple** when the editor names it in plain words (`display::NAMES`), points at
//! another table (it is shown as a name with a picker), or is a plain number/text of a known
//! group. Everything else - raw bytes, flag words, `Unknown` columns, internal handles - is
//! **advanced** and sits behind the "Advanced" switch, still reachable and still editable.

use super::model::{int_range, TableDoc};
use sf_data::fields::Kind;

/// The group a simple field is shown under.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Stats,
    Combat,
    Appearance,
    Cost,
    General,
    /// Only shown with the Advanced switch on.
    Advanced,
}

impl Group {
    /// The heading shown above the group's fields.
    pub fn title(self) -> &'static str {
        match self {
            Group::Stats => "Stats",
            Group::Combat => "Combat",
            Group::Appearance => "Appearance",
            Group::Cost => "Cost and trade",
            Group::General => "General",
            Group::Advanced => "Advanced (ids, flags, raw values)",
        }
    }

    /// The groups in the order the grid shows them.
    pub const ORDER: [Group; 6] = [
        Group::Stats,
        Group::Combat,
        Group::Appearance,
        Group::Cost,
        Group::General,
        Group::Advanced,
    ];
}

fn has_any(lower: &str, words: &[&str]) -> bool {
    words.iter().any(|w| lower.contains(w))
}

/// Which group a column belongs to. The decision uses the column name only, so it is the same for
/// every table; a column that is raw bytes, a flag word, unknown or an internal handle is
/// [`Group::Advanced`].
pub fn group(chunk: u16, column: &str, kind: Kind, is_reference: bool) -> Group {
    let lower = column.to_ascii_lowercase();
    if matches!(kind, Kind::Raw(_)) {
        return Group::Advanced;
    }
    if has_any(
        &lower,
        &["unknown", "unused", "reserved", "padding", "flag", "mask"],
    ) || lower == "type"
        || lower == "description"
        || lower.ends_with("handle")
        || lower == "creoid"
    {
        return Group::Advanced;
    }
    if has_any(
        &lower,
        &[
            "price", "cost", "coin", "gold", "silver", "merchant", "good", "amount",
        ],
    ) {
        return Group::Cost;
    }
    if has_any(
        &lower,
        &[
            "damage", "armour", "armor", "acbase", "resist", "speed", "range", "attack", "weapon",
            "mana", "spell", "aggro", "cast", "defen", "block", "chance",
        ],
    ) || lower == "ac"
    {
        return Group::Combat;
    }
    if has_any(
        &lower,
        &[
            "mesh", "icon", "scal", "size", "model", "texture", "colo", "sound", "anim",
            "portrait", "width", "height", "display", "alpha",
        ],
    ) {
        return Group::Appearance;
    }
    if has_any(
        &lower,
        &[
            "life",
            "health",
            "stamina",
            "strength",
            "agility",
            "dexterity",
            "intelligence",
            "wisdom",
            "charisma",
            "level",
            "xp",
            "morale",
            "race",
            "skill",
            "rank",
        ],
    ) {
        return Group::Stats;
    }
    // A reference is a name with a picker: always worth showing.
    if is_reference {
        return Group::General;
    }
    // Remaining plain numbers are general; a column whose only reading is "id" is internal.
    if lower.ends_with("id") && !is_reference && chunk != 0 {
        return Group::Advanced;
    }
    Group::General
}

/// The columns that store **milliseconds** (the engine turns them into ticks with ms * 10 / 1000,
/// 10 ticks per second: RTS-01 spawn time and research time, SPELL-01 cast and recast time). The
/// simple view shows and edits them as seconds.
pub fn is_milliseconds(chunk: u16, column: &str) -> bool {
    matches!(
        (chunk, column.to_ascii_lowercase().as_str()),
        (2005, "casttime") | (2036, "productiontime") | (2002, "casttime" | "recasttime")
    )
}

/// Milliseconds as seconds, up to three decimals without trailing zeros: 3000 -> "3 s".
pub fn seconds_text(ms: i64) -> String {
    let text = format!("{:.3}", ms as f64 / 1000.0);
    let text = text.trim_end_matches('0').trim_end_matches('.');
    format!("{text} s")
}

/// Ticks (10 per second, sf_game::TICKS_PER_SECOND) as seconds.
pub fn ticks_text(ticks: i64) -> String {
    seconds_text(ticks * 100)
}

/// Seconds typed by the author -> the stored milliseconds (rounded, never negative).
pub fn seconds_to_ms(seconds: f64) -> i64 {
    (seconds * 1000.0).round().max(0.0) as i64
}

/// What a field's number means, where the game data or the specs state it: shown next to the
/// editor so nobody has to guess. `None` when the column has no stated unit.
pub fn unit_hint(chunk: u16, column: &str) -> Option<&'static str> {
    let lower = column.to_ascii_lowercase();
    match (chunk, lower.as_str()) {
        (2005, "scaling") => Some("percent of the model"),
        (2005, "walkspeed" | "fightspeed" | "castspeed") => Some("100 = normal"),
        (2005, n) if n.starts_with("resist") => Some("percent"),
        (2024, "coindropaverage") => Some("copper (100 copper = 1 silver)"),
        (2024, "coindroprandom") => Some("percent"),
        (2003, "merchantpurchaseprice" | "merchantsellprice") => {
            Some("copper (100 copper = 1 silver)")
        }
        (_, "chance1" | "chance2" | "chance") => Some("percent"),
        _ => None,
    }
}

/// The range text of a field: its allowed values, or the length of a text. `None` for raw bytes.
pub fn range_text(kind: Kind) -> Option<String> {
    if let Some((min, max)) = int_range(kind) {
        return Some(format!("{min} to {max}"));
    }
    match kind {
        Kind::Str(max) => Some(format!("text, up to {max} letters")),
        Kind::F32 => Some("decimal number".to_string()),
        _ => None,
    }
}

/// One hit of the cross-table search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub chunk: u16,
    pub key: i64,
    pub name: String,
}

/// The tables the global search looks through, with the word shown for a hit.
pub const SEARCHED: &[(u16, &str)] = &[
    (2024, "Unit"),
    (2029, "Building"),
    (2003, "Item"),
    (2050, "Object"),
    (2054, "Spell"),
    (2022, "Race"),
];

/// Every named row whose name (or id) contains `needle`, over the player-facing tables, at most
/// `limit` of them. An empty needle finds nothing.
pub fn search_all(doc: &TableDoc, needle: &str, limit: usize) -> Vec<SearchHit> {
    let needle = needle.trim().to_lowercase();
    let mut out = Vec::new();
    if needle.is_empty() {
        return out;
    }
    for &(chunk, _) in SEARCHED {
        for key in doc.keys(chunk) {
            let name = doc.display_name(chunk, key);
            if name.is_empty() {
                continue;
            }
            if name.to_lowercase().contains(&needle) || key.to_string() == needle {
                out.push(SearchHit { chunk, key, name });
                if out.len() >= limit {
                    return out;
                }
            }
        }
    }
    out
}

/// The word for a searched table ("Unit"), else "Row".
pub fn table_word(chunk: u16) -> &'static str {
    SEARCHED
        .iter()
        .find(|(c, _)| *c == chunk)
        .map_or("Row", |(_, w)| w)
}

/// The most recently edited rows, newest first, without repeats.
#[derive(Clone, Debug, Default)]
pub struct Recent {
    rows: Vec<(u16, i64)>,
}

impl Recent {
    const LIMIT: usize = 8;

    /// Note an edit of this row: it moves to the front.
    pub fn touch(&mut self, chunk: u16, key: i64) {
        self.rows.retain(|r| *r != (chunk, key));
        self.rows.insert(0, (chunk, key));
        self.rows.truncate(Self::LIMIT);
    }

    pub fn rows(&self) -> &[(u16, i64)] {
        &self.rows
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn raw_flags_and_handles_are_advanced() {
        assert_eq!(group(2024, "Flags", Kind::U16, false), Group::Advanced);
        assert_eq!(
            group(2024, "Whatever", Kind::Raw(4), false),
            Group::Advanced
        );
        assert_eq!(
            group(2024, "Description", Kind::Str(24), false),
            Group::Advanced
        );
        assert_eq!(group(2005, "Unknown1", Kind::U8, false), Group::Advanced);
    }

    #[test]
    fn plain_columns_fall_into_the_four_groups() {
        assert_eq!(group(2005, "Strength", Kind::U8, false), Group::Stats);
        assert_eq!(group(2029, "LifePoints", Kind::U32, false), Group::Stats);
        assert_eq!(group(2005, "WalkSpeed", Kind::U16, false), Group::Combat);
        assert_eq!(group(2015, "DamageMax", Kind::U16, false), Group::Combat);
        assert_eq!(group(2005, "Scaling", Kind::U16, false), Group::Appearance);
        assert_eq!(
            group(2003, "MerchantPurchasePrice", Kind::U32, false),
            Group::Cost
        );
        assert_eq!(
            group(2024, "CoinDropAverage", Kind::U32, false),
            Group::Cost
        );
    }

    #[test]
    fn a_reference_is_always_shown() {
        assert_eq!(group(2024, "Faction", Kind::U8, true), Group::General);
        assert_eq!(
            group(2024, "SomeOtherID", Kind::U16, false),
            Group::Advanced
        );
    }

    #[test]
    fn groups_come_in_reading_order() {
        let mut sorted = Group::ORDER;
        sorted.sort();
        assert_eq!(sorted, Group::ORDER);
    }

    #[test]
    fn units_come_from_the_specs() {
        assert_eq!(unit_hint(2005, "Scaling"), Some("percent of the model"));
        assert_eq!(unit_hint(2040, "Chance1"), Some("percent"));
        assert_eq!(unit_hint(2024, "XP"), None);
    }

    #[test]
    fn ranges_are_spelled_out() {
        assert_eq!(range_text(Kind::U8).as_deref(), Some("0 to 255"));
        assert_eq!(
            range_text(Kind::Str(24)).as_deref(),
            Some("text, up to 24 letters")
        );
        assert_eq!(range_text(Kind::Raw(3)), None);
    }

    #[test]
    fn recent_rows_are_newest_first_without_repeats() {
        let mut r = Recent::default();
        r.touch(2024, 1);
        r.touch(2024, 2);
        r.touch(2024, 1);
        assert_eq!(r.rows(), &[(2024, 1), (2024, 2)]);
        for i in 0..20 {
            r.touch(2003, i);
        }
        assert_eq!(r.rows().len(), Recent::LIMIT);
        assert_eq!(r.rows()[0], (2003, 19));
    }
}
