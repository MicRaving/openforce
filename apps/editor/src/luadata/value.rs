// SPDX-License-Identifier: GPL-3.0-or-later
//! A plain value tree for the game's Lua data tables, and the writer that renders it
//! (`docs/spec/ASSETS-05-IMPORT.md` §9).
//!
//! The data the engine reads out of `script/sql_*.lua`, `object/object_effect_register.lua`
//! and their neighbours is one Lua table: string, number and boolean scalars, nested tables,
//! integer and name keys (EFFECT-01-01, ASSETS-05-8). This module keeps exactly that shape, so
//! it can be read, changed and written back without carrying the runtime's value types.
//!
//! # Rules this module keeps
//!
//! * **A Lua string is bytes.** A Rust `String` cannot hold arbitrary bytes, so every byte
//!   becomes the character of the same value (Latin-1) on the way in and the same byte on the
//!   way out; a round trip is byte-exact, and the 2002-era text in the shipped tables (CP1252)
//!   survives untouched.
//! * **A 4.0 number is a double.** Whole numbers are written without a decimal point and
//!   fractions through [`sf_lua::format_number`] (the reference's `%.16g`), so a written value
//!   reads back as the same `f64`.
//! * **Stable order, stable bytes.** Entries are stored in a vector, never in a hash map: the
//!   same table always writes the same bytes, and a table read from a file keeps the file's own
//!   order.
//! * **No panics on input.** A cyclic or too-deep table, an unterminated string or a chunk that
//!   returns no table is an error message, never a panic, and the reader is bounded.

use sf_lua::Value as LuaValue;

/// How deep a table may nest before the reader refuses it.
pub const MAX_DEPTH: usize = 32;

/// A table key: a name (`mesh = ...`) or an integer index (`[1] = ...`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key {
    Name(String),
    Index(i64),
}

impl Key {
    /// The key as Lua source spells it (`name` or `[1]`).
    pub fn write(&self) -> String {
        match self {
            Key::Name(name) => name.clone(),
            Key::Index(index) => format!("[{index}]"),
        }
    }
}

/// One value of the game's data tables.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// `nil` (only ever written where a field is explicitly cleared).
    Nil,
    Bool(bool),
    /// Every Lua 4.0 number is a double.
    Num(f64),
    /// Bytes, held one byte per character (see the module note).
    Str(String),
    Table(Table),
}

impl Value {
    /// A string value from text.
    pub fn str(text: &str) -> Value {
        Value::Str(text.to_string())
    }

    /// The string this value carries, if it is one.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// The number this value carries, if it is one.
    pub fn as_num(&self) -> Option<f64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }

    /// The table this value carries, if it is one.
    pub fn as_table(&self) -> Option<&Table> {
        match self {
            Value::Table(t) => Some(t),
            _ => None,
        }
    }

    /// Whether this is `nil`.
    pub fn is_nil(&self) -> bool {
        matches!(self, Value::Nil)
    }
}

/// A Lua table, in its own order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    entries: Vec<(Key, Value)>,
}

impl Table {
    pub fn new() -> Table {
        Table::default()
    }

    /// Every entry, in order.
    pub fn entries(&self) -> &[(Key, Value)] {
        &self.entries
    }

    /// How many entries the table holds.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Set `key`, keeping the position of an entry it already had.
    pub fn set(&mut self, key: Key, value: Value) {
        if let Some(slot) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            slot.1 = value;
            return;
        }
        self.entries.push((key, value));
    }

    /// Add a named field.
    pub fn set_name(&mut self, name: &str, value: Value) {
        self.set(Key::Name(name.to_string()), value);
    }

    /// Add an indexed entry.
    pub fn set_index(&mut self, index: i64, value: Value) {
        self.set(Key::Index(index), value);
    }

    /// The value of a key, named or indexed.
    pub fn field(&self, key: &Key) -> Option<&Value> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// The value of a named field.
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.entries
            .iter()
            .find(|(k, _)| matches!(k, Key::Name(n) if n == name))
            .map(|(_, v)| v)
    }

    /// The value at an integer index.
    pub fn get_index(&self, index: i64) -> Option<&Value> {
        self.entries
            .iter()
            .find(|(k, _)| *k == Key::Index(index))
            .map(|(_, v)| v)
    }

    /// The string of a named field.
    pub fn field_str(&self, name: &str) -> Option<&str> {
        self.get(name).and_then(Value::as_str)
    }

    /// The number of a named field.
    pub fn field_num(&self, name: &str) -> Option<f64> {
        self.get(name).and_then(Value::as_num)
    }

    /// The table of a named field.
    pub fn field_table(&self, name: &str) -> Option<&Table> {
        self.get(name).and_then(Value::as_table)
    }

    /// The integer indices in order, each with its entry.
    pub fn indexed(&self) -> Vec<(i64, &Value)> {
        self.entries
            .iter()
            .filter_map(|(k, v)| match k {
                Key::Index(i) => Some((*i, v)),
                Key::Name(_) => None,
            })
            .collect()
    }

    /// The highest integer index, if the table has any.
    pub fn max_index(&self) -> Option<i64> {
        self.indexed().into_iter().map(|(i, _)| i).max()
    }
}

/// A `sql_object.lua` row's `mesh` list, in order, as the stems a drawing names: the row's
/// `mesh` table's indexed values (one stem a row), else its single `mesh` string — empty when
/// the row carries neither (the shipped rows' `<...>` placeholders included).
pub(crate) fn row_meshes(row: &Table) -> Vec<String> {
    if let Some(list) = row.field_table("mesh") {
        list.indexed()
            .into_iter()
            .filter_map(|(_, value)| value.as_str().map(str::to_string))
            .collect()
    } else {
        row.field_str("mesh")
            .map(|stem| vec![stem.to_string()])
            .unwrap_or_default()
    }
}

/// Read a chunk that returns one table (`return { ... }`) into the plain tree.
///
/// The chunk runs in the project's Lua 4.0 runtime, so the reader accepts everything the
/// engine's own loader accepts, and nothing else. A chunk that raises, returns no table,
/// carries a non-integer table key or nests deeper than [`MAX_DEPTH`] is an error.
pub fn read(chunk_name: &str, src: &[u8]) -> Result<Table, String> {
    let mut state = sf_lua::State::new();
    sf_lua::install(&mut state);
    let values = sf_lua::run(&mut state, chunk_name, src).map_err(|e| e.message)?;
    table_of_results(chunk_name, &values)
}

/// The table a chunk returned, from the values the runtime produced (the second half of
/// [`read`], for a caller that ran the chunk itself — a compiled copy, say).
pub fn table_of_results(chunk_name: &str, values: &[LuaValue]) -> Result<Table, String> {
    let Some(first) = values.first() else {
        return Err(format!("{chunk_name} returns no value"));
    };
    table_of(chunk_name, first, 0)
}

fn table_of(chunk_name: &str, value: &LuaValue, depth: usize) -> Result<Table, String> {
    if depth > MAX_DEPTH {
        return Err(format!(
            "{chunk_name}: the table nests deeper than {MAX_DEPTH} levels"
        ));
    }
    let LuaValue::Table(cell) = value else {
        return Err(format!("{chunk_name}: not a table"));
    };
    let pairs = match cell.try_borrow() {
        Ok(table) => table.pairs(),
        Err(_) => return Err(format!("{chunk_name}: a table is being written while read")),
    };
    let mut out = Table::new();
    for (key, value) in pairs {
        let key = match &key {
            LuaValue::Str(bytes) => Key::Name(bytes_to_text(bytes)),
            LuaValue::Number(n) => {
                let index = *n as i64;
                if index as f64 != *n {
                    return Err(format!("{chunk_name}: table key {n} is not an integer"));
                }
                Key::Index(index)
            }
            LuaValue::Int(i) => Key::Index(*i),
            _ => {
                return Err(format!(
                    "{chunk_name}: a table key is not a name or a number"
                ))
            }
        };
        let value = match &value {
            LuaValue::Nil => Value::Nil,
            LuaValue::Bool(b) => Value::Bool(*b),
            LuaValue::Number(n) => Value::Num(*n),
            LuaValue::Int(i) => Value::Num(*i as f64),
            LuaValue::Str(bytes) => Value::Str(bytes_to_text(bytes)),
            LuaValue::Table(_) => Value::Table(table_of(chunk_name, &value, depth + 1)?),
            LuaValue::Function(_) | LuaValue::UserData(_) => {
                return Err(format!(
                    "{chunk_name}: a table holds a function or userdata, which is not data"
                ))
            }
        };
        out.set(key, value);
    }
    Ok(out)
}

/// Write a chunk that returns `table`, one row per line, as the game's own export spells it.
pub fn write(table: &Table) -> String {
    let mut out = String::from("return {\n");
    for (key, value) in table.entries() {
        out.push_str(&key.write());
        out.push_str(" = ");
        out.push_str(&write_inline(value));
        out.push_str(",\n");
    }
    out.push_str("}\n");
    out
}

/// Render one value on a single line (a row, a list, a function's table argument).
pub fn write_inline(value: &Value) -> String {
    match value {
        Value::Nil => "nil".to_string(),
        Value::Bool(true) => "true".to_string(),
        Value::Bool(false) => "false".to_string(),
        Value::Num(n) => number(*n),
        Value::Str(text) => quoted(text),
        Value::Table(table) => {
            let mut out = String::from("{");
            for (key, value) in table.entries() {
                out.push_str(&key.write());
                out.push_str(" = ");
                out.push_str(&write_inline(value));
                out.push_str(", ");
            }
            out.push('}');
            out
        }
    }
}

/// Render a list of strings as a Lua list (`{"a", "b", }`).
pub fn write_list(items: &[String]) -> String {
    let mut out = String::from("{");
    for item in items {
        out.push_str(&quoted(item));
        out.push_str(", ");
    }
    out.push('}');
    out
}

/// A number the way the reference writes it.
pub fn number(n: f64) -> String {
    sf_lua::format_number(n)
}

/// A string as a Lua 4.0 literal: printable ASCII stays, quotes and backslashes escape, every
/// other byte becomes a `\ddd` escape, so the bytes read back exactly. The char-to-byte mapping
/// is [`text_to_bytes`]'s (Latin-1); a character outside 0..=0xFF has no byte and becomes `?`.
pub fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        let code = c as u32;
        let byte = if code > 0xff { b'?' } else { code as u8 };
        match byte {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7e => out.push(char::from(byte)),
            other => {
                out.push('\\');
                out.push(char::from(b'0' + other / 100));
                out.push(char::from(b'0' + (other / 10) % 10));
                out.push(char::from(b'0' + other % 10));
            }
        }
    }
    out.push('"');
    out
}

/// Whether two values are the same Lua data, ignoring the order of a table's entries.
///
/// The compiled tables in the paks set their fields in a different order from the text (the Lua
/// 4.0 compiler builds a constructor's table back to front), so "the text is the bytecode's
/// data" must compare tables as maps, not as sequences.
pub fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Nil, Value::Nil) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Num(x), Value::Num(y)) => x == y,
        (Value::Str(x), Value::Str(y)) => x == y,
        (Value::Table(x), Value::Table(y)) => {
            x.len() == y.len()
                && x.entries()
                    .iter()
                    .all(|(key, value)| y.field(key).is_some_and(|other| same_value(value, other)))
        }
        _ => false,
    }
}

/// A Lua byte string as text, one byte per character (Latin-1; see the module note).
pub fn bytes_to_text(bytes: &[u8]) -> String {
    bytes.iter().map(|b| char::from(*b)).collect()
}

/// Text read by [`bytes_to_text`] back to its bytes.
pub fn text_to_bytes(text: &str) -> Vec<u8> {
    text.chars().map(|c| c as u32 as u8).collect()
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

    /// A table written and read again has the same values and the same order.
    #[test]
    fn a_written_table_reads_back_the_same() {
        let mut table = Table::new();
        table.set_index(3, Value::str("three"));
        table.set_index(
            5,
            Value::Table({
                let mut row = Table::new();
                row.set_name("name", Value::str("a \"quoted\" \\ name"));
                row.set_name(
                    "mesh",
                    Value::Table({
                        let mut list = Table::new();
                        list.set_index(1, Value::str("stem_a"));
                        list.set_index(2, Value::str("stem_b"));
                        list
                    }),
                );
                row.set_name("scale", Value::Num(100.0));
                row.set_name("factor", Value::Num(0.25));
                row.set_name("shadow", Value::Num(-1.5e-7));
                row
            }),
        );
        let text = write(&table);
        sf_lua::check("written", text.as_bytes()).expect("the writer's output parses");
        let back = read("written", text.as_bytes()).expect("the writer's output reads");
        assert_eq!(back, table);
    }

    /// A high byte (CP1252 text) survives the writer and the reader.
    #[test]
    fn bytes_survive_the_round_trip() {
        let src = b"return {[1] = {name=\"H\xe4ndler\", tid=1}}";
        let table = read("bytes", src).unwrap();
        assert_eq!(
            table
                .get_index(1)
                .and_then(Value::as_table)
                .unwrap()
                .field_str("name"),
            Some("H\u{00e4}ndler")
        );
        let text = write(&table);
        assert!(text.contains("\\228"), "{text}");
        let back = read("bytes", text.as_bytes()).unwrap();
        assert_eq!(back, table);
        assert_eq!(text_to_bytes("H\u{00e4}ndler"), b"H\xe4ndler");
    }

    #[test]
    fn a_whole_number_is_written_without_a_point_and_a_fraction_is_not() {
        assert_eq!(number(100.0), "100");
        assert_eq!(number(0.5), "0.5");
        // The reference prints a negative zero with its sign (`%.16g` of -0.0).
        assert_eq!(number(-0.0), "-0");
        let mut table = Table::new();
        table.set_name("scale", Value::Num(1.0));
        table.set_name("fade", Value::Num(0.1));
        let text = write(&table);
        assert!(text.contains("scale = 1,"), "{text}");
        assert!(text.contains("fade = 0.1,"), "{text}");
        let back = read("numbers", text.as_bytes()).unwrap();
        assert_eq!(back.field_num("fade"), Some(0.1));
    }

    #[test]
    fn a_chunk_that_is_not_a_table_is_an_error() {
        assert!(read("bad", b"return 3").is_err());
        assert!(read("bad", b"return nil").is_err());
        assert!(read("bad", b"this is not lua").is_err());
    }

    #[test]
    fn keys_keep_their_own_order() {
        let mut table = Table::new();
        table.set_name("b", Value::Num(2.0));
        table.set_name("a", Value::Num(1.0));
        table.set_index(7, Value::Num(7.0));
        let text = write(&table);
        let b = text.find("b =").unwrap();
        let a = text.find("a =").unwrap();
        assert!(b < a, "the stored order is kept, not sorted: {text}");
        assert_eq!(read("order", text.as_bytes()).unwrap(), table);
    }

    /// Every `sql_*.lua` of the official Lua tree reads, writes and reads back as the same value.
    /// This is the writer's whole contract over the shipped data (one test, the file count says
    /// how much of the tree it covered).
    #[test]
    fn every_sql_table_round_trips() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
        else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let root = crate::luadata::sources::root(&install);
        let dir = root.join("script");
        let mut files = 0usize;
        let mut rows = 0usize;
        let Ok(entries) = std::fs::read_dir(&dir) else {
            println!("skip: no {} folder", dir.display());
            return;
        };
        let mut paths: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("sql_") && n.ends_with(".lua"))
            })
            .collect();
        paths.sort();
        for path in &paths {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let src = std::fs::read(path).unwrap();
            let table = match read(&name, &src) {
                Ok(table) => table,
                Err(e) => panic!("{name}: {e}"),
            };
            let text = write(&table);
            sf_lua::check(&name, text.as_bytes()).unwrap_or_else(|e| panic!("{name}: {e}"));
            let back = read(&name, text.as_bytes()).unwrap();
            assert_eq!(back, table, "{name} does not round-trip");
            files += 1;
            rows += table.len();
        }
        println!(
            "{files} sql_*.lua file{}, {rows} row{} round-trip",
            crate::ui::widgets::plural_suffix(files),
            crate::ui::widgets::plural_suffix(rows)
        );
        assert_eq!(files, paths.len());
        assert!(files >= 9, "the tree has the nine sql_*.lua exports");
    }
}
