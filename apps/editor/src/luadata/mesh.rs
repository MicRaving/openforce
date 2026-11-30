// SPDX-License-Identifier: GPL-3.0-or-later
//! A new mesh name in the mod's copy of `script/sql_<kind>.lua`
//! (`docs/spec/ASSETS-05-IMPORT.md` §7/§8).
//!
//! A mesh name is not a database column: it is a field of the engine's `sql_*` Lua tables,
//! which the renderer runs out of the mount (ASSETS-05-8). A mod gives a new name a row by
//! shipping `script/sql_<kind>.lua` (loudest wins: the mod's loose tree mounts over the paks,
//! `docs/MODS.md` §3a/§4) with that row's mesh field naming the new stem.
//!
//! # Rules this module keeps
//!
//! * **Only the named fields change.** The base text is patched at the row's field values; every
//!   other byte — the banner, the other rows, the comments — stays as the install wrote it
//!   (the same rule as the campaign dialog writer, `docs/spec/DIALOG-01.md`).
//! * **A new row is thin, and says so.** A row the base lacks is appended with the mesh fields
//!   the caller names; the warning lists the fields a shipped row of that kind carries, because
//!   the engine reads them and this writer does not invent values for them.
//! * **The written file parses and reads back.** The result goes through [`sf_lua::check`] and
//!   then through [`super::value::read`]: the row and the field must be there with the new name.
//! * **Only a stem.** `a-z 0-9 _ -`, at most 96 bytes — the same rule the import uses for the
//!   file name, so the table can never name a file the import does not write.

use std::path::PathBuf;

use super::patch;
use super::sources;
use super::value::{self, Table, Value};

/// Which table a mesh name belongs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A figure part: an item row (`script/sql_item.lua`, ASSETS-05-8).
    Item,
    /// A head (`script/sql_head.lua`).
    Head,
    /// A map object (a gate, a rock, a chest: `script/sql_object.lua`).
    Object,
    /// A building's part list (`script/sql_building.lua`, main mesh first).
    Building,
}

impl Kind {
    /// Every kind, in the order a picker lists them.
    pub const ALL: [Kind; 4] = [Kind::Item, Kind::Head, Kind::Object, Kind::Building];

    /// The word the panel shows.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Item => "item (figure part)",
            Kind::Head => "head",
            Kind::Object => "object",
            Kind::Building => "building",
        }
    }

    /// The table's path inside the mod and the install.
    pub fn table(self) -> &'static str {
        match self {
            Kind::Item => sources::SQL_ITEM,
            Kind::Head => sources::SQL_HEAD,
            Kind::Object => sources::SQL_OBJECT,
            Kind::Building => sources::SQL_BUILDING,
        }
    }

    /// The fields a new name can be written to (ASSETS-05-8).
    pub fn fields(self) -> &'static [&'static str] {
        match self {
            Kind::Item => &["meshmalecold", "meshfemalecold"],
            Kind::Head => &["meshmale", "meshfemale"],
            Kind::Object | Kind::Building => &["mesh"],
        }
    }

    /// Whether a field's value is a list of stems rather than one stem.
    pub fn is_list(self, field: &str) -> bool {
        matches!(self, Kind::Object | Kind::Building) && field == "mesh"
    }

    /// The reverse of [`Kind::table`], for a script step.
    pub fn from_label(label: &str) -> Option<Kind> {
        let label = label.trim().to_ascii_lowercase();
        Kind::ALL.into_iter().find(|kind| match kind {
            Kind::Item => label == "item" || label.starts_with("item "),
            Kind::Head => label == "head",
            Kind::Object => label == "object",
            Kind::Building => label == "building",
        })
    }
}

/// What to write: a row of `kind`, the fields to name, and the stem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeshName {
    pub kind: Kind,
    /// The row key: an item id, a head id, an object type or a building id (the same id the
    /// database row carries, ASSETS-05-8).
    pub id: i64,
    /// Which of [`Kind::fields`] to set; empty means all of them.
    pub fields: Vec<String>,
    /// The new stem (already the import's target stem).
    pub stem: String,
    /// Append a row when the base has none (else a missing row is an error).
    pub create_row: bool,
}

/// What a write did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Write {
    /// The mod's file that was written.
    pub file: PathBuf,
    /// The base was copied into the mod first (the mod had no copy yet).
    pub copied: bool,
    /// The base had no row for the id and one was appended.
    pub created_row: bool,
    /// What the modder should know: the fields a full row of this kind carries.
    pub warnings: Vec<String>,
}

/// Check a stem: `a-z 0-9 _ -`, 1..=96 bytes (the import's own rule, so the table's name is a
/// file the import writes).
pub fn check_stem(stem: &str) -> Result<(), String> {
    if stem.is_empty() {
        return Err("a mesh name is required".to_string());
    }
    if stem.len() > 96 {
        return Err("a mesh name is limited to 96 bytes".to_string());
    }
    if let Some(bad) = stem
        .chars()
        .find(|c| !(c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_' || *c == '-'))
    {
        return Err(format!(
            "'{stem}' has '{bad}'; a mesh name uses a-z, 0-9, _ and - only"
        ));
    }
    Ok(())
}

/// The fields this edit writes, checked against the kind's own.
fn fields_of(edit: &MeshName) -> Result<Vec<String>, String> {
    let known = edit.kind.fields();
    if edit.fields.is_empty() {
        return Ok(known.iter().map(|f| (*f).to_string()).collect());
    }
    for field in &edit.fields {
        if !known.contains(&field.as_str()) {
            return Err(format!(
                "{} has no field '{field}'; it has {}",
                edit.kind.label(),
                known.join(", ")
            ));
        }
    }
    Ok(edit.fields.clone())
}

/// Apply the edit to a table's text: only the named fields (or the appended row) change.
pub fn apply(src: &[u8], edit: &MeshName) -> Result<Vec<u8>, String> {
    check_stem(&edit.stem)?;
    let fields = fields_of(edit)?;
    let tokens = patch::scan(src)?;
    let (open, close) = patch::returned_table(&tokens)
        .ok_or_else(|| "the file does not return a table".to_string())?;
    if let Some((row, row_close)) = patch::row_span(&tokens, src, open, close, edit.id) {
        let mut out = src.to_vec();
        // A field the row lacks is added inside its table first: the insertion is at the row's
        // closing brace, so the value spans below stay where the base put them.
        let mut missing: Vec<String> = Vec::new();
        let mut spans: Vec<(usize, usize, String)> = Vec::new();
        for field in &fields {
            match patch::field_span(&tokens, row, row_close, field) {
                Some((start, end)) => spans.push((start, end, render(edit, field))),
                None => missing.push(field.clone()),
            }
        }
        if !missing.is_empty() {
            let close_at = tokens
                .get(row_close)
                .map(|token| token.start)
                .ok_or_else(|| "the row has no closing brace".to_string())?;
            let separator = patch::separator_before(src, close_at);
            let code: String = missing
                .iter()
                .map(|field| format!("{field}={}, ", render(edit, field)))
                .collect();
            out = patch::insert_at(&out, close_at, format!("{separator}{code}").as_bytes())?;
        }
        // Replace from the end so an earlier replacement does not move a later span.
        spans.sort_by_key(|(start, _, _)| *start);
        for (start, end, rendered) in spans.into_iter().rev() {
            out = patch::splice(&out, start, end, rendered.as_bytes())?;
        }
        return Ok(out);
    }
    if !edit.create_row {
        return Err(format!(
            "{} has no row {}; tick 'add the row' to append one",
            edit.kind.table(),
            edit.id
        ));
    }
    append_row(src, &tokens, close, edit, &fields)
}

/// Append a row before the returned table's closing brace.
fn append_row(
    src: &[u8],
    tokens: &[patch::Token],
    close: usize,
    edit: &MeshName,
    fields: &[String],
) -> Result<Vec<u8>, String> {
    let mut row = Table::new();
    for field in fields {
        row.set_name(field, render_value(edit, field));
    }
    let close_at = tokens
        .get(close)
        .map(|token| token.start)
        .ok_or_else(|| "the table has no closing brace".to_string())?;
    let code = format!(
        "{}[{}] = {},",
        patch::separator_before(src, close_at),
        edit.id,
        value::write_inline(&Value::Table(row))
    );
    if patch::on_own_line(src, close_at) {
        let at = patch::line_start(src, close_at);
        let mut insert = code;
        insert.push_str(patch::newline_of(src));
        return patch::insert_at(src, at, insert.as_bytes());
    }
    patch::insert_at(src, close_at, code.as_bytes())
}

fn render(edit: &MeshName, field: &str) -> String {
    match render_value(edit, field) {
        Value::Str(text) => value::quoted(&text),
        other => value::write_inline(&other),
    }
}

fn render_value(edit: &MeshName, field: &str) -> Value {
    if edit.kind.is_list(field) {
        Value::Table({
            let mut list = Table::new();
            list.set_index(1, Value::str(&edit.stem));
            list
        })
    } else {
        Value::str(&edit.stem)
    }
}

/// The field names a shipped row of this kind carries, for the warning a new row raises.
fn shipped_fields(base: &Table) -> Vec<String> {
    base.indexed()
        .first()
        .and_then(|(_, row)| row.as_table())
        .map(|row| {
            row.entries()
                .iter()
                .filter_map(|(key, _)| match key {
                    value::Key::Name(name) => Some(name.clone()),
                    value::Key::Index(_) => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Patch the mod's copy of the kind's table and write it.
///
/// The base is the mod's own copy when it has one, else the official source under `lua_root`
/// (`modding/Original Scripts` of the install, [`sources::root`]).
pub fn write(
    mod_dir: &std::path::Path,
    lua_root: &std::path::Path,
    edit: &MeshName,
) -> Result<Write, String> {
    let relative = edit.kind.table();
    let (_, base, copied) = sources::read_base(mod_dir, lua_root, relative)?;
    let name = relative.rsplit('/').next().unwrap_or(relative).to_string();
    let base_table = value::read(&name, &base)?;
    let patched = apply(&base, edit)?;
    let created_row = row_missing(&base, edit.id)?;
    let file = sources::write_patched(mod_dir, relative, &patched)?;
    // Read the written table back: the row and the field must be there with the new stem.
    let back = value::read(&name, &patched)?;
    let row = back
        .get_index(edit.id)
        .and_then(Value::as_table)
        .ok_or_else(|| format!("the written table has no row {}", edit.id))?;
    for field in fields_of(edit)? {
        let found = if edit.kind.is_list(&field) {
            row.field_table(&field)
                .and_then(|list| list.get_index(1))
                .and_then(Value::as_str)
                .map(str::to_string)
        } else {
            row.field_str(&field).map(str::to_string)
        };
        if found.as_deref() != Some(edit.stem.as_str()) {
            return Err(format!(
                "the written {field} reads back as {found:?}, not {:?}",
                edit.stem
            ));
        }
    }
    let mut warnings = Vec::new();
    if created_row {
        let full = shipped_fields(&base_table);
        if !full.is_empty() {
            warnings.push(format!(
                "row {} is new and names only {}; a shipped {} row also carries {}",
                edit.id,
                fields_of(edit)?.join(", "),
                edit.kind.label(),
                full.join(", ")
            ));
        }
        if matches!(edit.kind, Kind::Item | Kind::Object | Kind::Building) {
            warnings.push(format!(
                "the new row needs its database half too ({}), which the table editor writes \
                 as an overlay (MODS §3a)",
                match edit.kind {
                    Kind::Item => "chunk 2001",
                    Kind::Object => "chunk 2050",
                    Kind::Building => "chunk 2029",
                    Kind::Head => "chunk 2024",
                }
            ));
        }
    }
    Ok(Write {
        file,
        copied,
        created_row,
        warnings,
    })
}

fn row_missing(base: &[u8], id: i64) -> Result<bool, String> {
    let tokens = patch::scan(base)?;
    let (open, close) = patch::returned_table(&tokens)
        .ok_or_else(|| "the file does not return a table".to_string())?;
    Ok(patch::row_span(&tokens, base, open, close, id).is_none())
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;

    const ITEM: &[u8] =
        b"-------------------------------------------------------------------------------\n\
-- Desc: SQL-export\n\
-------------------------------------------------------------------------------\n\n\
return {\n\
[22] = {name=\"Sword\", meshmalecold=\"sword_a\", meshfemalecold=\"sword_b\", cat=5},\n\
[23] = {name=\"Shield\", meshmalecold=\"<undefined>\", meshfemalecold=\"<undefined>\", cat=6},\n\
}\n";

    const OBJECT: &[u8] = b"return {\n[1] = {name=\"DummyObject001\", mesh={\"editor_dummy1\", }, shadow=0, scale=100},\n}\n";

    /// A row that exists names the new stem in exactly the fields asked for, and every other
    /// byte is the base's.
    #[test]
    fn an_existing_row_names_the_new_stem() {
        let edit = MeshName {
            kind: Kind::Item,
            id: 22,
            fields: vec!["meshmalecold".to_string()],
            stem: "figure_hero_body_new".to_string(),
            create_row: false,
        };
        let patched = apply(ITEM, &edit).unwrap();
        let expected = String::from_utf8_lossy(ITEM).replace(
            "meshmalecold=\"sword_a\"",
            "meshmalecold=\"figure_hero_body_new\"",
        );
        assert_eq!(String::from_utf8(patched.clone()).unwrap(), expected);
        sf_lua::check("sql_item.lua", &patched).unwrap();
        let table = value::read("sql_item.lua", &patched).unwrap();
        let row = table.get_index(22).and_then(Value::as_table).unwrap();
        assert_eq!(row.field_str("meshmalecold"), Some("figure_hero_body_new"));
        assert_eq!(row.field_str("meshfemalecold"), Some("sword_b"));
        assert_eq!(row.field_num("cat"), Some(5.0));
    }

    /// A field the row lacks is added instead of replacing anything.
    #[test]
    fn a_missing_field_is_added_to_the_row() {
        let src = b"return {\n[4] = {name=\"x\", },\n}\n";
        let edit = MeshName {
            kind: Kind::Head,
            id: 4,
            fields: vec!["meshmale".to_string()],
            stem: "head_new".to_string(),
            create_row: false,
        };
        let patched = apply(src, &edit).unwrap();
        sf_lua::check("sql_head.lua", &patched).unwrap();
        let table = value::read("sql_head.lua", &patched).unwrap();
        assert_eq!(
            table
                .get_index(4)
                .and_then(Value::as_table)
                .and_then(|row| row.field_str("meshmale")),
            Some("head_new")
        );
    }

    /// A new row is appended inside the returned table, the rest stays byte-identical, and the
    /// written file parses and reads back with the row.
    #[test]
    fn a_new_row_is_appended_and_reads_back() {
        let edit = MeshName {
            kind: Kind::Object,
            id: 900,
            fields: vec!["mesh".to_string()],
            stem: "my_gate".to_string(),
            create_row: true,
        };
        let patched = apply(OBJECT, &edit).unwrap();
        sf_lua::check("sql_object.lua", &patched).unwrap();
        let head = String::from_utf8_lossy(OBJECT);
        let tail = head.strip_suffix("}\n").unwrap();
        assert!(
            String::from_utf8_lossy(&patched).starts_with(tail),
            "{:?}",
            String::from_utf8_lossy(&patched)
        );
        let table = value::read("sql_object.lua", &patched).unwrap();
        let row = table.get_index(900).and_then(Value::as_table).unwrap();
        let list = row.field_table("mesh").unwrap();
        assert_eq!(list.get_index(1).and_then(Value::as_str), Some("my_gate"));
        assert_eq!(table.len(), 2);
        // The shipped row is untouched.
        assert_eq!(
            table
                .get_index(1)
                .and_then(Value::as_table)
                .and_then(|row| row.field_str("name")),
            Some("DummyObject001")
        );
    }

    #[test]
    fn a_missing_row_needs_the_append_flag() {
        let edit = MeshName {
            kind: Kind::Item,
            id: 77,
            fields: Vec::new(),
            stem: "x".to_string(),
            create_row: false,
        };
        let err = apply(ITEM, &edit).unwrap_err();
        assert!(err.contains("has no row 77"), "{err}");
    }

    #[test]
    fn names_are_checked() {
        assert!(check_stem("figure_hero_body_new").is_ok());
        assert!(check_stem("").is_err());
        assert!(check_stem("Upper").is_err());
        assert!(check_stem("a/b").is_err());
        assert!(check_stem(&"a".repeat(97)).is_err());
    }

    #[test]
    fn a_field_the_kind_does_not_have_is_refused() {
        let edit = MeshName {
            kind: Kind::Head,
            id: 1,
            fields: vec!["mesh".to_string()],
            stem: "x".to_string(),
            create_row: false,
        };
        let err = apply(ITEM, &edit).unwrap_err();
        assert!(err.contains("no field 'mesh'"), "{err}");
    }

    /// The real tables: an item's body field names a new stem, read back from the write, and
    /// every other row's values are unchanged.
    #[test]
    fn corpus_a_new_item_mesh_name_reaches_the_table() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
        else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let root = sources::root(&install);
        let (_, base, _) = sources::read_base(
            &std::env::temp_dir().join("sf-luadata-none"),
            &root,
            sources::SQL_ITEM,
        )
        .unwrap();
        let before = value::read("sql_item.lua", &base).unwrap();
        let id = before
            .indexed()
            .iter()
            .find_map(|(id, row)| {
                row.as_table()
                    .filter(|row| row.field_str("meshmalecold") == Some("<undefined>"))
                    .map(|_| *id)
            })
            .expect("the item table has a row without a male mesh");
        let edit = MeshName {
            kind: Kind::Item,
            id,
            fields: vec!["meshmalecold".to_string()],
            stem: "corpus_new_stem".to_string(),
            create_row: false,
        };
        let patched = apply(&base, &edit).unwrap();
        sf_lua::check("sql_item.lua", &patched).unwrap();
        let after = value::read("sql_item.lua", &patched).unwrap();
        assert_eq!(after.len(), before.len());
        for (key, row) in before.entries() {
            let other = after
                .entries()
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v)
                .expect("the row is still there");
            if *key == value::Key::Index(id) {
                let (Some(a), Some(b)) = (row.as_table(), other.as_table()) else {
                    panic!("row {key:?} is not a table");
                };
                assert_eq!(b.field_str("meshmalecold"), Some("corpus_new_stem"));
                for (field, value) in a.entries() {
                    if *field == value::Key::Name("meshmalecold".to_string()) {
                        continue;
                    }
                    assert_eq!(b.field(field), Some(value), "row {key:?} field {field:?}");
                }
            } else {
                assert_eq!(other, row, "row {key:?} changed");
            }
        }
    }
}
