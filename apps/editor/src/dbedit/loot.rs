// SPDX-License-Identifier: GPL-3.0-or-later
//! Loot on death: a unit's drop table (chunk 2040) and an object's (chest, chunk 2065), shown as
//! the rule rolls them and editable in place.
//!
//! # The rule these rows follow (LOOT-01-2, `crates/sf-game/src/loot.rs`)
//!
//! One row is one slot. A slot is rolled in order: item 1 when its chance is not 0 and
//! `roll(100) <= chance`, else item 2 the same way, else item 3 — which has no chance column at
//! all because it is the fallback. A slot whose first item is 0 drops nothing. So the row reads
//! "Iron sword 30 %, else Short bow 50 %, else Boots", and a chance of 0 reads "never".
//!
//! # Coins
//!
//! A unit's coins are its own columns (`CoinDropAverage` in copper, `CoinDropRandom` a percent
//! spread, chunk 2024; LOOT-01-3); they never lie on the corpse. They are shown in words under the
//! item slots.
//!
//! Every edit goes through [`TableDoc::set_child_field`], so it lands in the same
//! `data/<chunk id>.json` overlay as any other table edit.

use super::display;
use super::model::TableDoc;
use serde_json::Value;
use std::collections::HashMap;

/// A unit's drop table (`unit_loot`, 11-byte rows keyed by `UnitID`).
pub const UNIT_LOOT: u16 = 2040;
/// An object's drop table (`object_loot`, the same shape keyed by `ObjectID`; LOOT-01-1).
pub const OBJECT_LOOT: u16 = 2065;
/// The item table the slot ids point into.
pub const ITEMS: u16 = 2003;
/// How many rows a picker lists before the search has to narrow it.
const PICKER_ROWS: usize = 200;

/// One loot row as the rule reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    /// The row's position in the key's row set.
    pub index: usize,
    /// The three item ids, in roll order.
    pub items: [u16; 3],
    /// The first two items' chances in percent; the third item has none.
    pub chances: [u8; 2],
}

/// The slots of one unit or object, in table order.
pub fn slots(doc: &TableDoc, table: u16, key: i64) -> Vec<Slot> {
    doc.child_rows(table, key)
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let field = |name: &str| {
                row.fields
                    .iter()
                    .find(|f| f.name == name)
                    .and_then(|f| f.value.as_i64())
                    .unwrap_or(0)
            };
            Slot {
                index,
                items: [
                    u16::try_from(field("ItemID1")).unwrap_or(0),
                    u16::try_from(field("ItemID2")).unwrap_or(0),
                    u16::try_from(field("ItemID3")).unwrap_or(0),
                ],
                chances: [
                    u8::try_from(field("Chance1")).unwrap_or(0),
                    u8::try_from(field("Chance2")).unwrap_or(0),
                ],
            }
        })
        .collect()
}

/// An item id as the game names it, with a marker when the item table has no such row (the roll
/// skips an unknown item, LOOT-01-2).
fn item_name(doc: &TableDoc, item: u16) -> String {
    if item == 0 {
        return "nothing".to_string();
    }
    let name = doc.display_name(ITEMS, i64::from(item));
    if name.is_empty() {
        format!("item {item}")
    } else if !doc.has_baseline_row(ITEMS, i64::from(item)) {
        format!("{name} (item {item}, not in the item table)")
    } else {
        format!("{name} (item {item})")
    }
}

/// One slot as the sentence the rule reads: "Iron sword 30 %, else Short bow 50 %, else Boots".
///
/// A first item of 0 is a slot that drops nothing. A chance of 0 means the item never comes up
/// (the roll draws nothing for it, LOOT-01-2), so it reads "never".
pub fn slot_text(doc: &TableDoc, slot: &Slot) -> String {
    let [item1, item2, item3] = slot.items;
    if item1 == 0 {
        return "nothing".to_string();
    }
    let mut parts = Vec::new();
    for (at, item) in [item1, item2].into_iter().enumerate() {
        if item == 0 {
            continue;
        }
        let chance = slot.chances.get(at).copied().unwrap_or(0);
        let chance = if chance == 0 {
            "never".to_string()
        } else {
            format!("{chance} %")
        };
        parts.push(format!("{} {chance}", item_name(doc, item)));
    }
    if item3 != 0 {
        parts.push(format!("else {}", item_name(doc, item3)));
    } else if parts.is_empty() {
        return "nothing".to_string();
    }
    let mut out = String::new();
    for (at, part) in parts.iter().enumerate() {
        if at > 0 {
            out.push_str(", else ");
            // `parts` already spells the fallback items with "else"; keep one reading.
            out.push_str(part.trim_start_matches("else "));
        } else {
            out.push_str(part);
        }
    }
    out
}

/// A unit's coin drop in words (`CoinDropAverage` copper, `CoinDropRandom` percent; LOOT-01-3).
pub fn coin_text(average: u32, random: u16) -> String {
    if average == 0 {
        return "no coins".to_string();
    }
    let words = display::money(average);
    if random == 0 {
        format!("{average} copper every kill ({words})")
    } else {
        format!("{average} copper on average (±{random} %; {words})")
    }
}

/// The panel's own state: the picker searches and the last refusal.
#[derive(Default)]
pub struct LootState {
    /// The search typed into an item picker, by `(row, slot index, field)`.
    search: HashMap<(u16, usize, &'static str), String>,
    /// Why the last edit was refused, or that it landed.
    pub notice: Option<(bool, String)>,
}

/// One item picker: the current item, a searchable list of the item table. Returns the chosen id.
fn item_picker(
    ui: &mut egui::Ui,
    doc: &TableDoc,
    state: &mut LootState,
    row_key: (u16, usize, &'static str),
    current: u16,
) -> Option<u16> {
    let label = if current == 0 {
        "nothing".to_string()
    } else {
        let name = doc.display_name(ITEMS, i64::from(current));
        if name.is_empty() {
            format!("item {current}")
        } else {
            format!("{name} (#{current})")
        }
    };
    let mut chosen = None;
    egui::ComboBox::from_id_salt(("loot_pick", row_key))
        .selected_text(label)
        .show_ui(ui, |ui| {
            let search = state.search.entry(row_key).or_default();
            crate::ui::widgets::search_field(ui, search, "Search item");
            let needle = search.trim().to_lowercase();
            let mut shown = 0usize;
            egui::ScrollArea::vertical()
                .id_salt(("loot_pick_list", row_key))
                .max_height(230.0)
                .show(ui, |ui| {
                    if ui
                        .add(egui::Button::selectable(current == 0, "nothing"))
                        .clicked()
                    {
                        chosen = Some(0);
                        ui.close();
                    }
                    for key in doc.keys(ITEMS) {
                        if shown >= PICKER_ROWS {
                            ui.label(
                                egui::RichText::new(format!(
                                    "… more items: type to narrow (showing {PICKER_ROWS})"
                                ))
                                .weak(),
                            );
                            break;
                        }
                        let name = doc.display_name(ITEMS, key);
                        let line = if name.is_empty() {
                            format!("item {key}")
                        } else {
                            format!("{name} (#{key})")
                        };
                        if !needle.is_empty() && !crate::ui::widgets::search_matches(&needle, &line)
                        {
                            continue;
                        }
                        shown += 1;
                        if ui
                            .add(egui::Button::selectable(
                                current != 0 && i64::from(current) == key,
                                line,
                            ))
                            .clicked()
                        {
                            chosen = u16::try_from(key).ok();
                            ui.close();
                        }
                    }
                });
        });
    chosen
}

/// The editable loot section: one line per slot with its three item pickers and two chances, and
/// the coins for a unit. Returns whether an edit was made.
pub fn section(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    table: u16,
    key: i64,
    state: &mut LootState,
) -> bool {
    let mut edited = false;
    let rows = slots(doc, table, key);
    let heading = match table {
        UNIT_LOOT => "Loot on death",
        OBJECT_LOOT => "Loot in it",
        _ => "Loot",
    };
    ui.label(egui::RichText::new(heading).strong());
    let rule =
        "one slot at a time: the first item's chance, else the second's, else the third item";
    ui.label(egui::RichText::new(rule).weak().size(11.0))
        .on_hover_text(
            "LOOT-01-2: roll(100) <= chance; a chance of 0 draws nothing; the third item has no \
             chance because it is the fallback",
        );
    if rows.is_empty() {
        ui.label(egui::RichText::new("no slots: this one drops nothing").weak());
    }
    let mut remove: Option<usize> = None;
    for slot in &rows {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("#{}", slot.index))
                    .weak()
                    .monospace(),
            );
            for (at, item) in slot.items.iter().enumerate() {
                let field = match at {
                    0 => "ItemID1",
                    1 => "ItemID2",
                    _ => "ItemID3",
                };
                if let Some(chosen) = item_picker(ui, doc, state, (table, slot.index, field), *item)
                {
                    if *item != chosen {
                        match doc.set_child_field(
                            table,
                            key,
                            slot.index,
                            field,
                            Value::from(chosen),
                        ) {
                            Ok(()) => edited = true,
                            Err(e) => state.notice = Some((true, e.to_string())),
                        }
                    }
                }
                if at < 2 {
                    let chance_field = if at == 0 { "Chance1" } else { "Chance2" };
                    let mut chance = i64::from(slot.chances.get(at).copied().unwrap_or(0));
                    if ui
                        .add(
                            egui::DragValue::new(&mut chance)
                                .range(0..=100)
                                .speed(1.0)
                                .prefix(if at == 0 { "at " } else { "else " })
                                .suffix(" %"),
                        )
                        .on_hover_text(
                            "percent: the item comes up when roll(100) <= this; 0 draws nothing",
                        )
                        .changed()
                    {
                        match u8::try_from(chance)
                            .map_err(|_| "a chance is 0..=100".to_string())
                            .and_then(|chance| {
                                doc.set_child_field(
                                    table,
                                    key,
                                    slot.index,
                                    chance_field,
                                    Value::from(chance),
                                )
                                .map_err(|e| e.to_string())
                            }) {
                            Ok(()) => edited = true,
                            Err(e) => state.notice = Some((true, e)),
                        }
                    }
                }
            }
            if ui
                .small_button("remove")
                .on_hover_text("drop this slot")
                .clicked()
            {
                remove = Some(slot.index);
            }
        });
        ui.label(egui::RichText::new(slot_text(doc, slot)).small().weak());
    }
    if let Some(index) = remove {
        match doc.remove_child_row(table, key, index) {
            Ok(()) => edited = true,
            Err(e) => state.notice = Some((true, e.to_string())),
        }
    }
    if ui
        .button("Add a slot")
        .on_hover_text("a new row of the drop table: no items until one is picked")
        .clicked()
    {
        match doc.add_child_row(table, key) {
            Ok(()) => edited = true,
            Err(e) => state.notice = Some((true, e.to_string())),
        }
    }
    if let Some((is_error, text)) = &state.notice {
        let color = if *is_error {
            crate::ui::style::EMBER_FORGE.error
        } else {
            crate::ui::style::EMBER_FORGE.ok
        };
        ui.colored_label(color, text.as_str());
    }
    edited
}

/// The coins line of a unit row, read from the document (chunk 2024). `None` for a table that
/// stores no coin drop.
pub fn coins(doc: &TableDoc, unit_key: i64) -> Option<String> {
    let value = |field: &str| doc.value_of(2024, unit_key, field).and_then(|v| v.as_u64());
    let average = value("CoinDropAverage")?;
    let random = value("CoinDropRandom").unwrap_or(0);
    Some(coin_text(
        u32::try_from(average).unwrap_or(0),
        u16::try_from(random).unwrap_or(0),
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::dbedit::model::testutil::cff;
    use crate::dbedit::model::TableDoc;
    use sf_data::Database;

    /// A record of `chunk` with the values written at the field list's own offsets.
    fn record(chunk: u16, size: usize, values: &[(&str, i64)]) -> Vec<u8> {
        let spec = sf_data::fields::spec(chunk).unwrap();
        let mut row = vec![0u8; size];
        let mut at = 0usize;
        for field in spec.fields {
            if let Some((_, value)) = values.iter().find(|(n, _)| *n == field.name) {
                match field.kind.size() {
                    1 => row[at] = *value as u8,
                    2 => row[at..at + 2].copy_from_slice(&(*value as u16).to_le_bytes()),
                    4 => row[at..at + 4].copy_from_slice(&(*value as u32).to_le_bytes()),
                    _ => {}
                }
            }
            at += field.kind.size();
        }
        row
    }

    /// A unit with two slots and one object with a single slot.
    fn doc() -> TableDoc {
        let loot = |unit: u16, slot: u8, items: [i64; 3], chances: [i64; 2]| {
            record(
                2040,
                11,
                &[
                    ("UnitID", i64::from(unit)),
                    ("Count", i64::from(slot)),
                    ("ItemID1", items[0]),
                    ("Chance1", chances[0]),
                    ("ItemID2", items[1]),
                    ("Chance2", chances[1]),
                    ("ItemID3", items[2]),
                ],
            )
        };
        let items = [
            record(2003, 22, &[("ItemID", 100)]),
            record(2003, 22, &[("ItemID", 101)]),
            record(2003, 22, &[("ItemID", 102)]),
        ]
        .concat();
        let unit = record(
            2024,
            64,
            &[
                ("UnitID", 7),
                ("CoinDropAverage", 234),
                ("CoinDropRandom", 20),
            ],
        );
        let object = record(2050, 54, &[("ObjectID", 40)]);
        let gold = record(
            2065,
            11,
            &[
                ("ObjectID", 40),
                ("Count", 0),
                ("ItemID1", 102),
                ("Chance1", 100),
            ],
        );
        let db = Database::parse(&cff(&[
            (2024, 1, unit),
            (2003, 1, items),
            (2050, 1, object),
            (2040, 1, [loot(7, 0, [100, 101, 102], [30, 50])].concat()),
            (2065, 1, gold),
        ]))
        .unwrap();
        TableDoc::new(db)
    }

    /// The slot sentence follows the roll order, and the third item is the fallback.
    #[test]
    fn a_slot_reads_as_the_rule_rolls_it() {
        let doc = doc();
        let rows = slots(&doc, UNIT_LOOT, 7);
        assert_eq!(rows.len(), 1);
        let slot = rows[0];
        assert_eq!(slot.items, [100, 101, 102]);
        assert_eq!(slot.chances, [30, 50]);
        let text = slot_text(&doc, &slot);
        assert!(text.contains("30 %"), "{text}");
        assert!(text.contains("else "), "{text}");
        assert!(text.contains("50 %"), "{text}");
        // The third item carries no chance: it is what comes when neither roll succeeds.
        assert_eq!(text.matches("else").count(), 2, "{text}");
        assert!(
            !text[text.find("102").unwrap_or(0)..].contains('%'),
            "{text}"
        );
    }

    /// A zero chance means the item never comes up, and an empty slot drops nothing.
    #[test]
    fn a_zero_chance_and_an_empty_slot_read_as_such() {
        let doc = doc();
        let mut slot = slots(&doc, UNIT_LOOT, 7)[0];
        slot.chances = [0, 0];
        let text = slot_text(&doc, &slot);
        assert_eq!(text.matches("never").count(), 2, "{text}");
        slot.items = [0, 101, 102];
        assert_eq!(slot_text(&doc, &slot), "nothing");
    }

    /// Coins are said in words, and a row without a coin drop has none.
    #[test]
    fn coins_are_read_from_the_unit_row() {
        let doc = doc();
        let text = coins(&doc, 7).unwrap();
        assert!(text.contains("234 copper"), "{text}");
        assert!(text.contains("20 %"), "{text}");
        assert!(text.contains("2 silver"), "{text}");
        assert_eq!(coins(&doc, 99), None);
        assert_eq!(coin_text(0, 0), "no coins");
    }

    /// The corpus: a shipped chest (object 2091, "Treasure Chest Highend 01") has slots, and the
    /// preview capture shows them. Corpus-skipped.
    #[test]
    fn corpus_a_shipped_chest_has_its_loot_rows() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(doc) = TableDoc::load_install(std::path::Path::new(&install)) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        if !doc.has_table(OBJECT_LOOT) {
            println!("skip: this database has no object loot table");
            return;
        }
        let rows = slots(&doc, OBJECT_LOOT, 2091);
        assert!(!rows.is_empty(), "chest 2091 has no loot rows");
        let text = slot_text(&doc, &rows[0]);
        assert!(!text.is_empty());
        assert!(
            text != "nothing",
            "the chest's first slot drops nothing: {text}"
        );
        println!(
            "chest 2091: {} slot{}: {text}",
            rows.len(),
            crate::ui::widgets::plural_suffix(rows.len())
        );
        // A shipped unit with a coin drop says it in words.
        let coins = doc
            .keys(2024)
            .into_iter()
            .find_map(|unit| super::coins(&doc, unit));
        assert!(coins.is_some(), "no unit row carries a coin drop");
    }

    /// An object's chest row is the same shape; the section edits it through the document.
    #[test]
    fn an_object_slot_is_edited_as_a_row_set() {
        let mut doc = doc();
        let rows = slots(&doc, OBJECT_LOOT, 40);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].items, [102, 0, 0]);
        doc.set_child_field(OBJECT_LOOT, 40, 0, "ItemID2", Value::from(100))
            .unwrap();
        doc.set_child_field(OBJECT_LOOT, 40, 0, "Chance2", Value::from(25))
            .unwrap();
        let rows = slots(&doc, OBJECT_LOOT, 40);
        assert_eq!(rows[0].items, [102, 100, 0]);
        assert_eq!(rows[0].chances, [100, 25]);
        // And an added slot starts empty.
        doc.add_child_row(OBJECT_LOOT, 40).unwrap();
        let rows = slots(&doc, OBJECT_LOOT, 40);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].items, [0, 0, 0]);
    }
}
