// SPDX-License-Identifier: GPL-3.0-or-later
//! The spell data an install holds: the spell rows (chunk 2002), the spell lines (chunk 2054) and
//! the magic school each line belongs to (SPELL-01-01, SPELL-01-02).
//!
//! A **spell line** is one spell as a player learns it. The rows of chunk 2002 that share a line
//! id are its **levels**: every level carries its own mana, cast and recast time, range, target
//! types and handler parameters, and the requirement level of the first `SkillReq` entry says
//! which level it is (1..20 on the shipped data). The shipped table has 3,456 rows over 236
//! lines, 227 of which are used by a spell.
//!
//! This module decodes the **baseline** database only. The view reads a row's *effective* values
//! through `dbedit::model::TableDoc` (an overlay edit shows at once), and writes edits through
//! [`super::edit`]. The handler that turns a row into effect records is code (`sf-game`'s spell
//! families, SPELL-01-10); the visual cue is data in the shipped `object/object_effect_*.lua`
//! scripts (EFFECT-01-01), which a mod may shadow (MODS §4). Chunk 2056
//! (`spell_line_effects`) is **not** the cue link: the shipped data has two rows and no engine
//! reader (E-8), and the renderer keys a cue by `(effect type, line)` in the effect library
//! (EFFECT-01-02).

use std::collections::BTreeMap;

use sf_data::Database;
use sf_game::spells::{spell_job, SpellRow};

pub use super::jobinfo::{job_info, JobInfo};

/// The spell table (chunk 2002, 76-byte rows).
pub const SPELLS: u16 = 2002;
/// The spell-line table (chunk 2054, 75-byte rows).
pub const SPELL_LINES: u16 = 2054;
/// The unused per-line effect table (chunk 2056, 6-byte rows; E-8).
pub const SPELL_LINE_EFFECTS: u16 = 2056;

/// One spell line and what the editor shows of it besides its levels.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineMeta {
    pub id: u16,
    /// The `StringID` of the line's name in the text table (chunk 2016).
    pub text_id: u16,
    /// `MagicBase`: the resistance the resist roll uses (SPELL-01-02).
    pub school: u8,
    pub min_level: u8,
    pub max_level: u8,
    pub availability: u8,
    /// The raw `Flags` byte (bit 2 = auras, bit 4 = portrait icons; SPELL-01-02).
    pub flags: u8,
    /// The `UiHandle` (the icon handle, e.g. `ui_spell_EM_Fire_FireBurst`).
    pub handle: String,
    /// The spell ids of this line, lowest requirement level first.
    pub levels: Vec<u16>,
}

impl LineMeta {
    /// A line whose lasting spells show a portrait icon (`Flags` bit 4).
    pub fn portrait(&self) -> bool {
        self.flags & 0x10 != 0
    }

    /// A line whose lasting spells are auras (`Flags` bit 2).
    pub fn aura(&self) -> bool {
        self.flags & 0x04 != 0
    }
}

/// Every spell line and spell row of one database.
#[derive(Clone, Debug, Default)]
pub struct SpellBook {
    lines: BTreeMap<u16, LineMeta>,
    rows: BTreeMap<u16, SpellRow>,
}

impl SpellBook {
    /// Decode chunks 2002 and 2054 of a database. Rows with a duplicate id keep the first, as the
    /// engine's own `std::map<SpellID, ...>` does (SPELL-01-01).
    pub fn load(db: &Database) -> SpellBook {
        let mut rows = BTreeMap::new();
        if let Some(table) = db.table(SPELLS) {
            for record in table.iter() {
                if let Some(row) = SpellRow::from_bytes(record.bytes()) {
                    rows.entry(row.id).or_insert(row);
                }
            }
        }
        let mut lines: BTreeMap<u16, LineMeta> = BTreeMap::new();
        if let Some(table) = db.table(SPELL_LINES) {
            for record in table.iter() {
                let Some(id) = record.u16("SpellLineID") else {
                    continue;
                };
                lines.entry(id).or_insert_with(|| LineMeta {
                    id,
                    text_id: record.u16("StringID").unwrap_or(0),
                    school: record.u8("MagicBase").unwrap_or(0),
                    min_level: record.u8("MinLevel").unwrap_or(0),
                    max_level: record.u8("MaxLevel").unwrap_or(0),
                    availability: record.u8("Availability").unwrap_or(0),
                    flags: record.u8("Flags").unwrap_or(0),
                    handle: record.string_display("MeshName").unwrap_or_default(),
                    levels: Vec::new(),
                });
            }
        }
        let mut levels: BTreeMap<u16, Vec<(u8, u16)>> = BTreeMap::new();
        for row in rows.values() {
            levels
                .entry(row.line)
                .or_default()
                .push((level_of(row).unwrap_or(u8::MAX), row.id));
        }
        for (line, mut list) in levels {
            list.sort_unstable();
            let ids: Vec<u16> = list.into_iter().map(|(_, id)| id).collect();
            if let Some(meta) = lines.get_mut(&line) {
                meta.levels = ids;
            }
        }
        SpellBook { lines, rows }
    }

    /// Every line, in id order.
    pub fn lines(&self) -> impl Iterator<Item = &LineMeta> + '_ {
        self.lines.values()
    }

    /// One line by id.
    pub fn line(&self, id: u16) -> Option<&LineMeta> {
        self.lines.get(&id)
    }

    /// Add a line the document gained (the Duplicate button's copy): its meta, the spell rows
    /// of its levels inserted beside it.
    pub fn insert_line(&mut self, meta: LineMeta) {
        self.lines.insert(meta.id, meta);
    }

    /// Add (or replace) one spell row the document gained (a duplicated level's copy).
    pub fn insert_row(&mut self, row: SpellRow) {
        self.rows.insert(row.id, row);
    }

    /// Forget a line the document lost (a duplicate the Undo took back).
    pub fn remove_line(&mut self, id: u16) {
        self.lines.remove(&id);
    }

    /// One spell row by id.
    pub fn row(&self, spell: u16) -> Option<&SpellRow> {
        self.rows.get(&spell)
    }

    /// The line a spell belongs to.
    pub fn line_of(&self, spell: u16) -> Option<u16> {
        self.rows.get(&spell).map(|row| row.line)
    }

    /// How many spells the table has.
    pub fn spell_count(&self) -> usize {
        self.rows.len()
    }

    /// How many lines the line table has.
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// How many lines a spell uses.
    pub fn used_line_count(&self) -> usize {
        self.lines.values().filter(|l| !l.levels.is_empty()).count()
    }

    /// The handler job of a line (0: the spell is stored and never processed, SPELL-01-09).
    pub fn job_of(&self, line: u16) -> u16 {
        spell_job(line)
    }

    /// What the line's handler reads from the row (SPELL-01-T2), when the job has an entry.
    pub fn job_of_line_info(&self, line: u16) -> Option<&'static JobInfo> {
        job_info(spell_job(line))
    }

    /// The lines grouped by magic school, the schools ascending; lines without a school (0) are
    /// their own group.
    pub fn by_school(&self) -> BTreeMap<u8, Vec<&LineMeta>> {
        let mut out: BTreeMap<u8, Vec<&LineMeta>> = BTreeMap::new();
        for line in self.lines.values() {
            out.entry(line.school).or_default().push(line);
        }
        out
    }
}

impl SpellBook {
    /// What a line holds, said as the data says it: how many spell rows it has and which
    /// requirement levels they carry (`"21 rows · levels 1..20, 101"` for the shipped Pain
    /// line). A line record's `MinLevel`/`MaxLevel` is not used: it does not bound its rows
    /// (lines 230..233 record 12 and hold levels 13..20). A line record that no spell row
    /// points at says so (the shipped table has a second "Decay" line, 17, of this kind).
    pub fn rows_words(&self, line: &LineMeta) -> String {
        let rows: Vec<Option<u8>> = line
            .levels
            .iter()
            .filter_map(|spell| self.row(*spell))
            .map(level_of)
            .collect();
        level_words(&rows)
    }
}

/// [`SpellBook::rows_words`] of the rows' requirement levels (`None`: a row with none).
fn level_words(rows: &[Option<u8>]) -> String {
    if rows.is_empty() {
        return "unused: no spell rows".to_string();
    }
    let mut levels: Vec<u8> = rows.iter().copied().flatten().collect();
    levels.sort_unstable();
    levels.dedup();
    let mut runs: Vec<(u8, u8)> = Vec::new();
    for level in levels {
        match runs.last_mut() {
            Some((_, high)) if level.checked_sub(*high) == Some(1) => *high = level,
            _ => runs.push((level, level)),
        }
    }
    let count = match rows.len() {
        1 => "1 row".to_string(),
        n => format!("{n} rows"),
    };
    if runs.is_empty() {
        return format!("{count} · no level");
    }
    let mut parts: Vec<String> = runs
        .into_iter()
        .map(|(low, high)| {
            if low == high {
                low.to_string()
            } else {
                format!("{low}..{high}")
            }
        })
        .collect();
    if rows.contains(&None) {
        parts.push("none".to_string());
    }
    format!("{count} · levels {}", parts.join(", "))
}
/// The requirement level of a spell row: the level of its first requirement entry, `None` when no
/// entry names an ability. The shipped rows order 1..20 this way (SPELL-01-T2).
pub fn level_of(row: &SpellRow) -> Option<u8> {
    row.requirements
        .iter()
        .find(|req| req[0] != 0)
        .map(|req| req[2])
}

/// The magic school's name (`MagicBase`, SPELL-01-02).
pub fn school_name(school: u8) -> &'static str {
    match school {
        0 => "no school (no resistance)",
        1 => "fire",
        2 => "ice",
        3 => "black",
        4 => "mind",
        5 => "elemental (fire/ice)",
        _ => "unknown school",
    }
}

/// `CastType1`, the target relation (SPELL-01-01).
pub fn relation_name(value: u8) -> &'static str {
    match value {
        1 => "enemy",
        2 => "friend / own side",
        3 => "any figure",
        _ => "unknown relation",
    }
}

/// `CastType2`, the target kind (SPELL-01-01).
pub fn target_kind_name(value: u8) -> &'static str {
    match value {
        1 => "a figure",
        4 => "a map position (area)",
        5 => "a map position (tower / wave)",
        _ => "unknown target",
    }
}

/// The values a `CastType1` combo offers.
pub const RELATIONS: &[u8] = &[1, 2, 3];
/// The values a `CastType2` combo offers.
pub const TARGET_KINDS: &[u8] = &[1, 4, 5];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dbedit::model::TableDoc;
    use std::path::Path;

    fn corpus() -> Option<(TableDoc, SpellBook)> {
        let install = std::env::var("SPELLFORCE_INSTALL").ok()?;
        let doc = TableDoc::load_install(Path::new(&install)).ok()?;
        let book = SpellBook::load(doc.baseline());
        Some((doc, book))
    }

    /// The shipped install's inventory: the counts SPELL-01-T2 cites, and the shape the view
    /// relies on (every used line has a handler or is one of the five inert lines).
    #[test]
    fn the_shipped_spell_inventory_has_the_counts_the_spec_cites() {
        let Some((_doc, book)) = corpus() else {
            println!("skip: the corpus is absent");
            return;
        };
        assert_eq!(book.spell_count(), 3456);
        assert_eq!(book.line_count(), 236);
        assert_eq!(book.used_line_count(), 227);
        let mut schools = BTreeMap::new();
        for (school, lines) in book.by_school() {
            schools.insert(school, lines.len());
        }
        assert_eq!(
            schools,
            BTreeMap::from([(0, 96), (1, 17), (2, 14), (3, 58), (4, 47), (5, 4)]),
            "the line count per MagicBase"
        );
        // Pain (line 18) has 21 levels, the first one spell 14 with level 1.
        let pain = book.line(18).expect("line 18 is Pain");
        assert_eq!(pain.levels.len(), 21);
        assert_eq!(pain.levels.first().copied(), Some(14));
        assert_eq!(pain.school, 3);
        let first = book.row(14).expect("spell 14");
        assert_eq!(level_of(first), Some(1));
        assert_eq!(first.mana, 15);
        assert_eq!(first.params[0], 10);
        // Every line a spell uses has a job, and a job other than 0 has its SPELL-01-T2 entry.
        let mut inert = 0;
        for line in book.lines().filter(|l| !l.levels.is_empty()) {
            let job = book.job_of(line.id);
            if job == 0 {
                inert += 1;
            } else {
                assert!(
                    book.job_of_line_info(line.id).is_some(),
                    "line {} uses job {job}, which SPELL-01-T2 does not list",
                    line.id
                );
            }
        }
        assert_eq!(inert, 5, "the five inert lines of SPELL-01-T2");
    }

    #[test]
    fn a_lines_words_name_its_rows_levels_and_an_empty_line() {
        let twenty: Vec<Option<u8>> = (1..=20).map(Some).chain([Some(101)]).collect();
        assert_eq!(level_words(&twenty), "21 rows · levels 1..20, 101");
        assert_eq!(level_words(&[None, None]), "2 rows · no level");
        assert_eq!(level_words(&[Some(3), None]), "2 rows · levels 3, none");
        assert_eq!(level_words(&[Some(101)]), "1 row · levels 101");
        assert_eq!(level_words(&[]), "unused: no spell rows");
        let Some((doc, book)) = corpus() else {
            println!("skip: the corpus is absent");
            return;
        };
        let line = |id| book.line(id).expect("a shipped line");
        assert_eq!(book.rows_words(line(18)), "21 rows · levels 1..20, 101");
        let odd = book.row(1628).expect("spell 1628");
        assert_eq!((odd.line, level_of(odd)), (18, Some(101)));
        // The two "Decay" lines are two records of the shipped table with one name.
        assert_eq!(doc.text(line(16).text_id), doc.text(line(17).text_id));
        assert_eq!(book.rows_words(line(16)), "20 rows · levels 1..20");
        assert_eq!(book.rows_words(line(17)), "unused: no spell rows");
    }
    #[test]
    fn the_school_and_target_names_are_decoded() {
        assert_eq!(school_name(3), "black");
        assert_eq!(relation_name(1), "enemy");
        assert_eq!(target_kind_name(5), "a map position (tower / wave)");
    }
}
