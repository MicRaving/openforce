// SPDX-License-Identifier: GPL-3.0-or-later
//! Human-readable names for the database's columns (design: "Name", "Hit points", "Owner",
//! "Build time", never a raw column name as the main label).
//!
//! A label is looked up in [`NAMES`] first — one entry per column whose official name is a
//! programmer's word (`ACBase`, `LifePoints`, `ManaUsage`). The table's chunk id is part of the
//! key, because the same word means different things in different tables (`Count` is a stack size
//! on an item and a slot index on a loot row). Every other column falls back to
//! [`sentence`]: `CamelCase` split into words, first letter capitalised.
//!
//! [`tooltip`] is what the panel shows on hover: the row's table (its name and chunk id), the raw
//! column name and the storage kind — so the raw name stays reachable without being the label.
//!
//! The names come from the game's own words where it has them (`docs/spec/EDITOR-DATA.md` records
//! the source of each); the rest are a plain reading of the column's role.

use sf_data::fields::Kind;

/// The curated display names: `(chunk, column, label)`.
///
/// A label here is the game's term for the value where the documentation uses one (hit points for
/// a building's `LifePoints`, build time for the work a construction takes) and a plain reading of
/// the column elsewhere.
const NAMES: &[(u16, &str, &str)] = &[
    // Every table: the row's identity and its text id are shown in the header, never as fields.
    (0, "StringID", "Name"),
    (0, "UIExtTTId", "Description"),
    // units (2024).
    (2024, "CreoID", "Creature"),
    (2024, "XP", "Experience"),
    (2024, "XPThreshold", "Experience to the next level"),
    (2024, "CoinDropAverage", "Coins dropped (average, copper)"),
    (2024, "CoinDropRandom", "Coins dropped (spread, percent)"),
    (2024, "Type", "Combat class"),
    (2024, "MeatAmount", "Meat on the corpse"),
    (2024, "ACBase", "Armour base"),
    (2024, "Description", "Handle"),
    (2024, "Flags", "Flags"),
    // creature_parameters (2005).
    (2005, "Level", "Level"),
    (2005, "Race", "Race"),
    (2005, "Agility", "Agility"),
    (2005, "Charisma", "Charisma"),
    (2005, "Dexterity", "Dexterity"),
    (2005, "Intelligence", "Intelligence"),
    (2005, "Stamina", "Stamina"),
    (2005, "Strength", "Strength"),
    (2005, "Wisdom", "Wisdom"),
    (2005, "Scaling", "Size (percent of the model)"),
    (2005, "WalkSpeed", "Walk speed"),
    (2005, "FightSpeed", "Fight speed"),
    (2005, "CastSpeed", "Cast speed"),
    (2005, "ManaUsage", "Mana cost"),
    (2005, "CastTime", "Build time"),
    (2005, "EquipMode", "Equipment mode"),
    (2005, "RandomInit", "Random start"),
    (2005, "ResistFire", "Fire resistance"),
    (2005, "ResistIce", "Ice resistance"),
    (2005, "ResistBlackMagic", "Black magic resistance"),
    (2005, "ResistMindMagic", "Mind magic resistance"),
    // buildings (2029).
    (2029, "RaceID", "Race"),
    (2029, "WorkerPlaces", "Worker places"),
    (2029, "MaxWorkers", "Most workers"),
    (2029, "LifePoints", "Hit points"),
    (2029, "CenterOfRotationX", "Centre of rotation, x"),
    (2029, "CenterOfRotationY", "Centre of rotation, y"),
    (2029, "OutlineCount", "Footprint outlines"),
    (2029, "SpecialWalkJobDuration", "Special walk time"),
    (2029, "DependentBuildingID", "Needs the building"),
    (2029, "AngleOffset", "Angle offset"),
    // buildings' costs (2031).
    (2031, "GoodID", "Resource"),
    (2031, "Amount", "Amount"),
    // upgrades (2036).
    (2036, "BuildingID", "Researched at"),
    (2036, "ResWood", "Wood"),
    (2036, "ResStone", "Stone"),
    (2036, "ResIron", "Iron"),
    (2036, "ResLenya", "Lenya"),
    (2036, "ResAria", "Aria"),
    (2036, "ResMithril", "Mithril"),
    (2036, "ResFood", "Food"),
    (2036, "MeshName", "Model"),
    (2036, "ProductionTime", "Research time"),
    // objects (2050).
    (2050, "ObjectID", "Id"),
    (2050, "Flags", "Flags"),
    (2050, "FlattenMode", "Flattening"),
    (2050, "OutlineCount", "Footprint outlines"),
    (2050, "Group", "Model group"),
    (2050, "ResourceAmount", "Resource amount"),
    (2050, "Height", "Height (cells)"),
    (2050, "Width", "Width (cells)"),
    // items (2003) and their children (2004, 2012, 2015).
    (2003, "ItemType1", "Category"),
    (2003, "ItemType2", "Subcategory"),
    (2003, "CreoID", "Creature"),
    (2003, "UnitID", "Unit"),
    (2003, "BuildingID", "Building"),
    (2003, "Flags", "Flags"),
    (2003, "MerchantPurchasePrice", "Price (copper)"),
    (2003, "MerchantSalesPrice", "Sale price (copper)"),
    (2003, "SetID", "Item set"),
    (2004, "Life", "Hit points bonus"),
    (2004, "Mana", "Mana bonus"),
    (2004, "AC", "Armour bonus"),
    (2004, "Strength", "Strength bonus"),
    (2004, "Stamina", "Stamina bonus"),
    (2004, "Agility", "Agility bonus"),
    (2004, "Dexterity", "Dexterity bonus"),
    (2004, "Charisma", "Charisma bonus"),
    (2004, "Intelligence", "Intelligence bonus"),
    (2004, "Wisdom", "Wisdom bonus"),
    (2004, "WalkSpeed", "Walk speed bonus"),
    (2004, "FightSpeed", "Fight speed bonus"),
    (2004, "CastSpeed", "Cast speed bonus"),
    (2012, "Count", "Pictures"),
    (2012, "MeshName", "Icon model"),
    (2012, "DisplayMode", "Display mode"),
    (2012, "UseAlphaMesh", "Uses the alpha mesh"),
    (2015, "DamageMin", "Damage, least"),
    (2015, "DamageMax", "Damage, most"),
    (2015, "RangeMin", "Range, least"),
    (2015, "RangeMax", "Range, most"),
    (2015, "Speed", "Swing time"),
    (2015, "WeaponType", "Weapon type"),
    (2015, "WeaponMaterial", "Material"),
    // spells (2002) and spell lines (2054).
    (2002, "SpellLine", "Spell line"),
    (2002, "SkillReq", "Skill required"),
    (2002, "ManaUsage", "Mana cost"),
    (2002, "CastTime", "Cast time"),
    (2002, "RecastTime", "Recast time"),
    (2002, "RangeMin", "Range, least"),
    (2002, "RangeMax", "Range, most"),
    (2002, "Faction", "Faction"),
    (2002, "TargetType", "Target"),
    (2002, "Params", "Handler parameters"),
    (2002, "EffectPower", "Effect power"),
    (2002, "EffectRange", "Effect radius"),
    (2054, "MagicBase", "Magic school"),
    (2054, "MinLevel", "First level"),
    (2054, "MaxLevel", "Last level"),
    (2054, "Availability", "Availability"),
    (2054, "MeshName", "Icon model"),
    // loot rows (2040 units, 2065 objects).
    (2040, "Count", "Slot"),
    (2040, "ItemID1", "First item"),
    (2040, "Chance1", "First item's chance (percent)"),
    (2040, "ItemID2", "Second item"),
    (2040, "Chance2", "Second item's chance (percent)"),
    (2040, "ItemID3", "Third item"),
    (2065, "Count", "Slot"),
    (2065, "ItemID1", "First item"),
    (2065, "Chance1", "First item's chance (percent)"),
    (2065, "ItemID2", "Second item"),
    (2065, "Chance2", "Second item's chance (percent)"),
    (2065, "ItemID3", "Third item"),
    // army-unit costs (2028) and producers (2001); spells a unit knows (2026).
    (2028, "Good", "Resource"),
    (2028, "Count", "Amount"),
    (2001, "Count", "Amount"),
    (2001, "BuildingID", "Produced at"),
    (2026, "Count", "Level"),
    (2026, "SpellID", "Spell"),
    // equipment (2025).
    (2025, "SlotType", "Slot"),
    (2025, "ItemID", "Item"),
    // races (2022).
    (2022, "CreoID", "Creature"),
    (2022, "Faction", "Faction"),
    (2022, "Morale", "Morale"),
    (2022, "GroupSizeMax", "Largest group"),
    (2022, "GroupSizeMin", "Smallest group"),
];

/// The label of one column of one table: the curated name, else the column split into words.
pub fn name(chunk: u16, column: &str) -> String {
    let exact = NAMES
        .iter()
        .find(|(c, n, _)| *c == chunk && n.eq_ignore_ascii_case(column));
    let generic = NAMES
        .iter()
        .find(|(c, n, _)| *c == 0 && n.eq_ignore_ascii_case(column));
    match exact.or(generic) {
        Some((_, _, label)) => (*label).to_string(),
        None => sentence(column),
    }
}

/// A raw column name as a readable label: `ManaUsage` → "Mana usage", `ItemID1` → "Item id 1".
///
/// The rule is only about spelling: a space goes in before a capital that follows a lower-case
/// letter or a digit and before a capital that starts a new word after two capitals (`IDCard` →
/// "ID card"); a digit run keeps its own word. Nothing is renamed.
pub fn sentence(column: &str) -> String {
    let mut out = String::with_capacity(column.len() + 4);
    let chars: Vec<char> = column.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        let previous = i.checked_sub(1).and_then(|p| chars.get(p)).copied();
        let next = chars.get(i + 1).copied();
        let boundary = match (previous, next) {
            (Some(prev), _) if prev.is_ascii_digit() && !c.is_ascii_digit() => true,
            (Some(prev), _) if !prev.is_ascii_digit() && c.is_ascii_digit() => true,
            (Some(prev), Some(next)) => {
                (prev.is_ascii_lowercase() && c.is_ascii_uppercase())
                    || (prev.is_ascii_uppercase()
                        && c.is_ascii_uppercase()
                        && next.is_ascii_lowercase())
            }
            (Some(_), None) => false,
            _ => false,
        };
        if boundary && !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
        }
        out.push(*c);
    }
    let mut lowercase = out.to_lowercase();
    if let Some(first) = lowercase.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    lowercase
}

/// What the hover text of a field says: the table (name and chunk id), the raw column and the
/// storage kind — the raw name stays reachable without being the label.
pub fn tooltip(chunk: u16, column: &str, kind: Kind) -> String {
    let table = sf_data::fields::spec(chunk).map_or("?", |spec| spec.name);
    format!(
        "table {table} (chunk {chunk}) · column {column} · {}",
        kind_text(kind)
    )
}

/// A storage kind in words.
pub fn kind_text(kind: Kind) -> String {
    match kind {
        Kind::U8 => "unsigned byte".to_string(),
        Kind::U16 => "unsigned word".to_string(),
        Kind::U32 => "unsigned double word".to_string(),
        Kind::I8 => "signed byte".to_string(),
        Kind::I16 => "signed word".to_string(),
        Kind::I32 => "signed double word".to_string(),
        Kind::F32 => "32-bit float".to_string(),
        Kind::Str(n) => format!("text, {n} bytes (Windows-1252)"),
        Kind::Raw(n) => format!("raw, {n} bytes"),
    }
}

/// A race's name as a player reads it (the catalogue's one rule, `plain_race_name`, so every view
/// agrees): "Player Race Human" -> "Human", "Clan Orc 1 (Grarg)" -> "Orc 1 (Grarg)".
pub fn race_name(text: &str) -> String {
    crate::catalog::kinds::plain_race_name(text)
}

/// Copper as the game counts it: 100 copper to a silver, 100 silver to a gold
/// (`sf_game::loot::split_money`).
pub fn money(copper: u32) -> String {
    let (gold, silver, copper) = sf_game::loot::split_money(copper);
    let mut parts = Vec::new();
    if gold > 0 {
        parts.push(format!("{gold} gold"));
    }
    if silver > 0 {
        parts.push(format!("{silver} silver"));
    }
    if copper > 0 || parts.is_empty() {
        parts.push(format!("{copper} copper"));
    }
    parts.join(", ")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// A curated name wins over the spelling rule, and the rule covers the rest.
    #[test]
    fn curated_names_win_and_the_rest_is_split_into_words() {
        assert_eq!(name(2029, "LifePoints"), "Hit points");
        assert_eq!(name(2024, "ACBase"), "Armour base");
        assert_eq!(name(2002, "ManaUsage"), "Mana cost");
        assert_eq!(name(2005, "ManaUsage"), "Mana cost");
        // Unknown column of a known table: the spelling rule.
        assert_eq!(name(2099, "MaxWorkers"), "Max workers");
        assert_eq!(name(2099, "UIExtTTId"), "Description");
        assert_eq!(sentence("ItemID1"), "Item id 1");
        assert_eq!(sentence("IDCard"), "Id card");
    }

    /// The table's chunk is part of the key: `Count` is a slot on a loot row and an amount on a
    /// cost row.
    #[test]
    fn a_column_name_can_mean_different_things_in_different_tables() {
        assert_eq!(name(2040, "Count"), "Slot");
        assert_eq!(name(2028, "Count"), "Amount");
        assert_eq!(name(2012, "Count"), "Pictures");
        assert_ne!(name(2040, "Count"), name(2028, "Count"));
    }

    /// The tooltip keeps the raw column and the chunk reachable.
    #[test]
    fn the_tooltip_names_the_table_column_and_kind() {
        let text = tooltip(2024, "ACBase", Kind::U16);
        assert!(text.contains("units"), "{text}");
        assert!(text.contains("2024"), "{text}");
        assert!(text.contains("ACBase"), "{text}");
        assert!(text.contains("unsigned word"), "{text}");
    }

    /// Coins are read in gold, silver and copper.
    #[test]
    fn money_is_counted_in_gold_silver_and_copper() {
        assert_eq!(money(0), "0 copper");
        assert_eq!(money(7), "7 copper");
        assert_eq!(money(234), "2 silver, 34 copper");
        assert_eq!(money(10_203), "1 gold, 2 silver, 3 copper");
    }
}
