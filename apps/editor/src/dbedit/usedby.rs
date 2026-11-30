// SPDX-License-Identifier: GPL-3.0-or-later
//! Which rows name a row: the catalogue's **Used by** links (UX-14).
//!
//! The reference map ([`super::refs`]) says which field of which table holds another table's id.
//! This module walks it backwards: for one row it scans every table whose field points at that
//! table and collects the rows whose value equals the id. The result is grouped by the
//! referencing table, in chunk order, with the field that names the row kept (`UnitSpells.SpellID`
//! and `ItemEffects.SpellID` are two different uses of one spell).
//!
//! Two references are deliberately not uses:
//!
//! * the **text** table (2016): every named row stores its own name there, so the link would only
//!   ever answer "the row itself";
//! * a table's reference to **its own** chunk (`CreatureParameters.CreoID` already points at 2005):
//!   the creature row would report itself.
//!
//! The scan runs on demand (a click or a step selects a row) and the catalogue caches the answer
//! per document revision. Each table keeps at most [`PER_TABLE`] hits and at most [`TABLES`]
//! tables are listed, with `more` saying that the table held others - enough for a panel and
//! never a stall on a table with thousands of rows.

use super::model::TableDoc;
use super::refs;

/// The text table (2016): a row's own name lives there, so it is never a *use* of the row.
const TEXT: u16 = 2016;

/// The most hits one referencing table lists.
pub const PER_TABLE: usize = 12;
/// The most tables a row's panel lists.
pub const TABLES: usize = 12;

/// One row that names the row on show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UseHit {
    /// The referencing table.
    pub chunk: u16,
    /// The referencing row's key.
    pub key: i64,
    /// The field that carries the id.
    pub field: &'static str,
}

/// One referencing table and the rows that name the row on show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsedByGroup {
    pub chunk: u16,
    /// The hits, in row order; at most [`PER_TABLE`].
    pub hits: Vec<UseHit>,
    /// Whether the table holds more hits than the list keeps.
    pub more: bool,
}

/// Every table that names a `target` row, with the rows that name `id`.
pub fn used_by(doc: &TableDoc, target: u16, id: i64) -> Vec<UsedByGroup> {
    // The referencing tables, once each, in the order the reference map lists them.
    let mut tables: Vec<u16> = Vec::new();
    for reference in refs::REFERENCES {
        if reference.target != target
            || reference.chunk == target
            || reference.chunk == TEXT
            || !doc.has_table(reference.chunk)
        {
            continue;
        }
        if !tables.contains(&reference.chunk) {
            tables.push(reference.chunk);
        }
    }
    tables.sort_unstable();
    tables.truncate(TABLES);
    let mut out = Vec::new();
    for chunk in tables {
        let fields: Vec<&'static str> = refs::REFERENCES
            .iter()
            .filter(|r| r.chunk == chunk && r.target == target)
            .map(|r| r.field)
            .collect();
        let mut group = UsedByGroup {
            chunk,
            hits: Vec::new(),
            more: false,
        };
        'rows: for key in doc.keys(chunk) {
            for field in &fields {
                if doc.value_of(chunk, key, field).and_then(|v| v.as_i64()) != Some(id) {
                    continue;
                }
                if group.hits.len() >= PER_TABLE {
                    group.more = true;
                    break 'rows;
                }
                group.hits.push(UseHit { chunk, key, field });
            }
        }
        if !group.hits.is_empty() {
            out.push(group);
        }
    }
    out
}

/// The hits the panel lists, plus one for each table that held more: the number its "Used by"
/// line shows (a lower bound, marked with a `+` where `more` is set).
pub fn listed(groups: &[UsedByGroup]) -> usize {
    groups
        .iter()
        .map(|group| group.hits.len() + usize::from(group.more))
        .sum()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::dbedit::model::testutil::cff;
    use crate::dbedit::model::TableDoc;
    use sf_data::Database;

    /// One record of a table's field map, with the named values laid in.
    fn record(chunk: u16, values: &[(&str, i64)]) -> Vec<u8> {
        let spec = sf_data::fields::spec(chunk).unwrap();
        let mut row = vec![0u8; usize::from(spec.record_size)];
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

    /// A unit 7 named by text 100, two unit-spell rows of 7 and one of 8, and one army cost of 7.
    fn doc() -> TableDoc {
        let mut text = vec![0u8; 566];
        text[0..2].copy_from_slice(&100u16.to_le_bytes());
        text[2] = 1;
        text[54..61].copy_from_slice(b"Warden\0");
        let units = [
            record(2024, &[("UnitID", 7), ("StringID", 100)]),
            record(2024, &[("UnitID", 8), ("StringID", 0)]),
        ]
        .concat();
        let spells = [
            record(2026, &[("UnitID", 7), ("SpellID", 30)]),
            record(2026, &[("UnitID", 7), ("SpellID", 31)]),
            record(2026, &[("UnitID", 8), ("SpellID", 30)]),
        ]
        .concat();
        let costs = record(2028, &[("UnitID", 7), ("Good", 1), ("Count", 50)]);
        let items = record(2003, &[("ItemID", 9), ("UnitID", 7)]);
        let db = Database::parse(&cff(&[
            (2016, 1, text),
            (2024, 1, units),
            (2026, 1, spells),
            (2028, 1, costs),
            (2003, 1, items),
        ]))
        .unwrap();
        TableDoc::new(db)
    }

    /// A unit is named by its spell rows, its army cost and the item that summons it; its own name
    /// row and its own table are not uses.
    #[test]
    fn a_units_uses_are_its_children_and_the_items_that_name_it() {
        let doc = doc();
        let groups = used_by(&doc, 2024, 7);
        let chunks: Vec<u16> = groups.iter().map(|g| g.chunk).collect();
        assert_eq!(chunks, vec![2003, 2026, 2028]);
        let spells = groups.iter().find(|g| g.chunk == 2026).unwrap();
        // A child table is addressed by its parent's id, so the unit's two spell rows are one
        // row set: one link, not two.
        assert_eq!(spells.hits.len(), 1);
        assert_eq!(spells.hits[0].key, 7);
        assert_eq!(spells.hits[0].field, "UnitID");
        assert!(!spells.more);
        // The text table is never a use, and neither is a table's own reference.
        assert!(!groups.iter().any(|g| g.chunk == 2016 || g.chunk == 2024));
        // Unit 8 is named by its one spell row only.
        let groups = used_by(&doc, 2024, 8);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].chunk, 2026);
        assert_eq!(groups[0].hits.len(), 1);
    }

    /// The panel's count is the kept hits plus one for each table that held more.
    #[test]
    fn the_count_says_what_the_panel_lists() {
        let doc = doc();
        let groups = used_by(&doc, 2024, 7);
        assert_eq!(listed(&groups), 3);
        assert!(used_by(&doc, 2024, 99).is_empty());
    }

    /// The shipped database: a unit that unit-spells name is found, and the group's size is the
    /// same as a direct scan of that child table.
    #[test]
    fn corpus_a_units_spell_rows_are_found() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(doc) = TableDoc::load_install(std::path::Path::new(&install)) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        let Some(unit) = doc
            .keys(2026)
            .into_iter()
            .find_map(|key| doc.value_of(2026, key, "UnitID").and_then(|v| v.as_i64()))
        else {
            println!("skip: this database has no unit spells");
            return;
        };
        let expected = doc
            .keys(2026)
            .into_iter()
            .filter(|key| doc.value_of(2026, *key, "UnitID").and_then(|v| v.as_i64()) == Some(unit))
            .count();
        let groups = used_by(&doc, 2024, unit);
        let group = groups
            .iter()
            .find(|g| g.chunk == 2026)
            .expect("the unit's spell table names it");
        assert_eq!(group.hits.len(), expected.min(PER_TABLE));
        assert_eq!(group.more, expected > PER_TABLE);
    }
}
