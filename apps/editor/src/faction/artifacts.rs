// SPDX-License-Identifier: GPL-3.0-or-later
//! Lua art rows a copied faction needs beside its CFF rows.
//!
//! Building and monument models are not GameData columns: `script/sql_building.lua` and
//! `script/sql_object.lua` map the type id to mesh stems (EDITOR-DATA-6, ASSETS-05-8). A copy with
//! fresh building/monument ids must copy those rows too. This module captures the source rows and
//! writes them into the mod's own shadowing Lua files on Save.

use crate::dbedit::model::TableDoc;
use crate::faction::wizard::{NewFactionReport, OutlineRow};
use crate::luadata::value::{self, Table, Value};
use crate::luadata::{patch, sources};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Pending Lua row copies and the copied footprints. They are ordinary mod files, not CFF
/// overlay rows (the outlines use the loader's own `outline_sets` format).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptArtifacts {
    lua_root: Option<PathBuf>,
    rows: BTreeMap<&'static str, Vec<(i64, Value)>>,
    /// The copied variable-length outline records (2030 building, 2057 object footprints),
    /// written on Save.
    outlines: Vec<OutlineRow>,
    pub warnings: Vec<String>,
}

impl ScriptArtifacts {
    /// Read the source Lua tables and capture every copied building/monument row.
    pub fn capture(doc: &TableDoc, report: &NewFactionReport, mod_dir: Option<&Path>) -> Self {
        let mut out = Self {
            outlines: report.outline_rows.clone(),
            ..Self::default()
        };
        if report.buildings.is_empty() && report.source_monument.is_none() {
            return out;
        }
        let Some(install) = install_root(doc) else {
            out.warnings.push(
                "the database path does not name an install; Lua art rows were not captured"
                    .to_string(),
            );
            return out;
        };
        let root = sources::root(&install);
        let building_rows = match read_table(&root, sources::SQL_BUILDING, mod_dir) {
            Ok(table) => table,
            Err(error) => {
                out.warnings.push(error);
                Table::new()
            }
        };
        let object_rows = match read_table(&root, sources::SQL_OBJECT, mod_dir) {
            Ok(table) => table,
            Err(error) => {
                out.warnings.push(error);
                Table::new()
            }
        };
        let mut buildings = Vec::new();
        for (old, new) in &report.buildings {
            if let Some(row) = building_rows.get_index(i64::from(*old)) {
                buildings.push((i64::from(*new), row.clone()));
            } else {
                out.warnings.push(format!(
                    "{} has no building row {}; the copied building has no model",
                    sources::SQL_BUILDING,
                    old
                ));
            }
        }
        let mut objects = Vec::new();
        if let (Some(old), Some(new)) = (report.source_monument, report.monument) {
            if let Some(row) = object_rows.get_index(i64::from(old)) {
                objects.push((i64::from(new), row.clone()));
            } else {
                out.warnings.push(format!(
                    "{} has no monument row {old}; the copied monument has no model",
                    sources::SQL_OBJECT
                ));
            }
        }
        if !buildings.is_empty() {
            out.rows.insert(sources::SQL_BUILDING, buildings);
        }
        if !objects.is_empty() {
            out.rows.insert(sources::SQL_OBJECT, objects);
        }
        out.lua_root = Some(root);
        out
    }

    /// Merge the captured rows into the mod's current copy (or the install source) and write it.
    pub fn write(&self, mod_dir: &Path) -> Result<Vec<PathBuf>, String> {
        let mut written = Vec::new();
        if let Some(root) = self.lua_root.as_ref() {
            for (relative, rows) in &self.rows {
                let (_, bytes, _) = sources::read_base(mod_dir, root, relative)?;
                let patched = patch_rows(relative, &bytes, rows)?;
                written.push(sources::write_patched(mod_dir, relative, &patched)?);
            }
        }
        // The copied footprints: the loader's `outline_sets` overlays (`docs/MODS.md` 3a), one
        // file per chunk, so a copied building keeps the source's ground outline.
        for (chunk, text) in outline_overlays(&self.outlines) {
            let data = mod_dir.join("data");
            std::fs::create_dir_all(&data)
                .map_err(|error| format!("{}: {error}", data.display()))?;
            let path = data.join(format!("{chunk}.json"));
            std::fs::write(&path, text).map_err(|error| format!("{}: {error}", path.display()))?;
            written.push(path);
        }
        Ok(written)
    }

    /// Add another copy's rows, so creating two factions before Save loses neither.
    pub fn absorb(&mut self, mut other: Self) {
        if self.lua_root.is_none() {
            self.lua_root = other.lua_root.take();
        }
        for (path, rows) in other.rows {
            self.rows.entry(path).or_default().extend(rows);
        }
        self.outlines.append(&mut other.outlines);
        self.warnings.append(&mut other.warnings);
    }

    /// Whether there is anything to flush on Save.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.outlines.is_empty()
    }
}

/// The copied outline records as the shared loader's `outline_sets` overlays (`docs/MODS.md` 3a),
/// one JSON text per chunk (2030 building outlines, 2057 object outlines), keyed by the new id.
/// A record is `{key u16, OutlineID u8, bCastShadow u8, Count u8}` and `Count` `{x i16, y i16}`
/// points; a record shorter than its count is skipped. [`ScriptArtifacts::write`] writes them on
/// Save (`<mod>/data/2030.json` and `2057.json`); the faction22 fixture calls this directly.
pub fn outline_overlays(rows: &[OutlineRow]) -> BTreeMap<u16, String> {
    let mut sets: BTreeMap<u16, BTreeMap<u16, Vec<serde_json::Value>>> = BTreeMap::new();
    for (chunk, _old, new, bytes) in rows {
        let (Some(&outline), Some(&shadow), Some(&count)) =
            (bytes.get(2), bytes.get(3), bytes.get(4))
        else {
            continue;
        };
        let points: Vec<serde_json::Value> = bytes
            .get(5..5 + usize::from(count) * 4)
            .unwrap_or(&[])
            .as_chunks::<4>()
            .0
            .iter()
            .map(|[x0, x1, y0, y1]| {
                let (x, y) = (
                    i16::from_le_bytes([*x0, *x1]),
                    i16::from_le_bytes([*y0, *y1]),
                );
                serde_json::Value::from(vec![i64::from(x), i64::from(y)])
            })
            .collect();
        if points.len() != usize::from(count) {
            continue;
        }
        sets.entry(*chunk)
            .or_default()
            .entry(*new)
            .or_default()
            .push(serde_json::json!({
                "fields": { "OutlineID": outline, "bCastShadow": shadow },
                "points": points,
            }));
    }
    sets.into_iter()
        .map(|(chunk, keys)| {
            let sets: Vec<serde_json::Value> = keys
                .into_iter()
                .map(|(key, rows)| serde_json::json!({ "key": key, "rows": rows }))
                .collect();
            let text = serde_json::to_string_pretty(&serde_json::json!({ "outline_sets": sets }))
                .unwrap_or_default();
            (chunk, text)
        })
        .collect()
}

fn patch_rows(relative: &str, src: &[u8], rows: &[(i64, Value)]) -> Result<Vec<u8>, String> {
    let tokens = patch::scan(src)?;
    let (open, close) = patch::returned_table(&tokens)
        .ok_or_else(|| format!("{relative} does not return a table"))?;
    let close_at = tokens
        .get(close)
        .map(|token| token.start)
        .ok_or_else(|| format!("{relative} has no closing brace"))?;
    let mut out = src.to_vec();
    let mut replacements = Vec::new();
    let mut missing = Vec::new();
    for (id, row) in rows {
        let code = value::write_inline(row);
        if let Some((brace, end)) = patch::row_span(&tokens, src, open, close, *id) {
            let (Some(start), Some(finish)) = (
                tokens.get(brace).map(|token| token.start),
                tokens.get(end).map(|token| token.end),
            ) else {
                return Err(format!("{relative}: row {id} has no byte span"));
            };
            replacements.push((start, finish, code));
        } else {
            missing.push(format!("[{id}] = {code},"));
        }
    }
    replacements.sort_by_key(|(start, _, _)| *start);
    let mut delta = 0i64;
    for (start, end, code) in replacements.into_iter().rev() {
        out = patch::splice(&out, start, end, code.as_bytes())?;
        delta += i64::try_from(code.len()).unwrap_or(i64::MAX)
            - i64::try_from(end.saturating_sub(start)).unwrap_or(i64::MAX);
    }
    if !missing.is_empty() {
        let adjusted = i64::try_from(close_at)
            .unwrap_or(i64::MAX)
            .saturating_add(delta);
        let adjusted = usize::try_from(adjusted)
            .map_err(|_| format!("{relative}: inserted rows overflow the file offset"))?;
        let separator = patch::separator_before(&out, adjusted);
        let mut insert = String::from(separator);
        if patch::on_own_line(&out, adjusted) {
            insert.push_str(&patch::line_indent(&out, adjusted));
        }
        insert.push_str(&missing.join(patch::newline_of(&out)));
        insert.push_str(patch::newline_of(&out));
        out = patch::insert_at(&out, adjusted, insert.as_bytes())?;
    }
    Ok(out)
}

fn read_table(root: &Path, relative: &str, mod_dir: Option<&Path>) -> Result<Table, String> {
    let own = mod_dir
        .map(|dir| dir.join(relative))
        .filter(|path| crate::staged::is_file(path));
    let path = own.unwrap_or_else(|| root.join(relative));
    let bytes =
        crate::staged::read(&path).ok_or_else(|| format!("{}: cannot be read", path.display()))?;
    if bytes.first() == Some(&0x1b) {
        return Err(format!(
            "{} is compiled Lua; a copy needs source text",
            path.display()
        ));
    }
    value::read(relative, &bytes)
}

fn install_root(doc: &TableDoc) -> Option<PathBuf> {
    let path = Path::new(&doc.baseline().path);
    let data = path.parent()?;
    let parent = data.parent()?;
    let candidates = [parent, parent.parent()?];
    candidates
        .into_iter()
        .map(Path::to_path_buf)
        .find(|candidate| {
            candidate.join("data").join("GameData.cff").is_file()
                || candidate
                    .join("shard0")
                    .join("data")
                    .join("GameData.cff")
                    .is_file()
        })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    /// FACTION-01/EDITOR-FACTION-3: the wizard's raw outline records become the loader's
    /// `outline_sets` overlays on Save, so a copied building keeps the source's footprint.
    #[test]
    fn save_writes_the_copied_footprints_as_outline_sets() {
        let mut record = vec![0u8, 0, 1, 1, 4];
        record[0..2].copy_from_slice(&42u16.to_le_bytes());
        for (x, y) in [(-140i16, -70i16), (140, -70), (140, 210), (-140, 210)] {
            record.extend_from_slice(&x.to_le_bytes());
            record.extend_from_slice(&y.to_le_bytes());
        }
        let artifacts = ScriptArtifacts {
            outlines: vec![(2030, 4, 42, record)],
            ..ScriptArtifacts::default()
        };
        assert!(!artifacts.is_empty());
        let dir = std::env::temp_dir().join(format!("faction22-outlines-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let written = artifacts.write(&dir).unwrap();
        assert_eq!(written, vec![dir.join("data").join("2030.json")]);
        let text = std::fs::read_to_string(&written[0]).unwrap();
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        let sets = json["outline_sets"].as_array().unwrap();
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0]["key"], 42);
        let rows = sets[0]["rows"].as_array().unwrap();
        assert_eq!(rows[0]["fields"]["OutlineID"], 1);
        assert_eq!(rows[0]["fields"]["bCastShadow"], 1);
        assert_eq!(rows[0]["points"].as_array().unwrap().len(), 4);
        assert_eq!(rows[0]["points"][0][0], -140);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn copied_lua_rows_replace_or_append_without_rewriting_the_file() {
        let src = b"return {\n[1] = { mesh = {\"old\"} },\n}\n";
        let mut replacement = Table::new();
        replacement.set_name(
            "mesh",
            Value::Table({
                let mut list = Table::new();
                list.set_index(1, Value::str("new"));
                list
            }),
        );
        let mut appended = Table::new();
        appended.set_name("mesh", Value::str("monument"));
        let patched = patch_rows(
            "sql_building.lua",
            src,
            &[(1, Value::Table(replacement)), (2, Value::Table(appended))],
        )
        .unwrap();
        assert!(patched.starts_with(b"return {\n"));
        assert!(!patched.windows(3).any(|bytes| bytes == b"old"));
        let table = value::read("sql_building.lua", &patched).unwrap();
        assert_eq!(
            table
                .get_index(1)
                .unwrap()
                .as_table()
                .unwrap()
                .field_table("mesh")
                .unwrap()
                .get_index(1)
                .unwrap()
                .as_str(),
            Some("new")
        );
        assert_eq!(
            table
                .get_index(2)
                .unwrap()
                .as_table()
                .unwrap()
                .field_str("mesh"),
            Some("monument")
        );
    }
}
