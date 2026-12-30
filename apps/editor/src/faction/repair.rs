// SPDX-License-Identifier: GPL-3.0-or-later
//! The FACTION-01-6 repair: a mod race whose monument object kind stands in the editor's first
//! mod range (`0x400..=0x4FF`, `sf_game::rts::objects::LEGACY_MOD_MONUMENT_KINDS`) copied its
//! monument's object row over a row of the shipped drawn-object library (`script/sql_object.lua`
//! starts its drawn scenery at `0x400` = 1024, the water reed), so every such object on every map
//! draws as that monument. The editor now allocates from `0x1000..=0x10FF`
//! (`MOD_MONUMENT_KINDS`); a mod made before keeps the overwritten row until it is repaired.
//!
//! The old editor wrote the monument's Lua model row into the mod's own `script/sql_object.lua`
//! at the legacy key (`faction/artifacts.rs`, `ScriptArtifacts::write`), so there the shipped
//! row is gone too, not only in the data. The repair moves the whole monument off the shipped
//! row, in the mod's own files, as one operation (`run`):
//!
//! 1. the race's object row (chunk `2050`) is re-keyed from the legacy kind to a free kind of
//!    [`MOD_MONUMENT_KINDS`] (one the object table does not describe, no other race names and
//!    the mod's Lua does not carry),
//! 2. the object's outline rows (chunk `2057`) move with it,
//! 3. every race row's `MonumentObject` (chunk `2037`) that names the legacy kind takes the new
//!    kind — two races of the mod may stand on the same legacy kind, and both move,
//! 4. the monument's Lua row in the mod's own `script/sql_object.lua` moves to the new key, and
//!    the shipped library's row is written back at the legacy key, so the reed shows through
//!    again and the moved monument keeps its meshes,
//! 5. every `0x1E` special of the legacy kind in the mod's own maps takes the new kind, so the
//!    placed monuments keep their drawing.
//!
//! The maps, the Lua file and the data are staged first and swapped in together: a failure
//! leaves every file byte-identical, and the confirmation names that Undo does not cover the
//! move (the files are written, so the document folds it into its undo states —
//! `TableDoc::fold_saved`). The game still places a legacy special (`FACTION-01-6`), so nothing
//! else reads the old kind.

use super::model::{OBJECTS, OBJECT_OUTLINES, RACE_EXTENSION};
use crate::dbedit::model::{DocEdits, FieldEdits, TableDoc};
use sf_map::{ChunkEdit, MapDocument};
use std::path::{Path, PathBuf};

use sf_game::rts::objects::{LEGACY_MOD_MONUMENT_KINDS, MOD_MONUMENT_KINDS};

/// The legacy monument kind a race's `MonumentObject` names, when it stands in the old range.
pub fn legacy_kind(doc: &TableDoc, race: u8) -> Option<u16> {
    let kind = doc
        .value_of(RACE_EXTENSION, i64::from(race), "MonumentObject")
        .and_then(|value| value.as_i64())
        .and_then(|value| u16::try_from(value).ok())?;
    LEGACY_MOD_MONUMENT_KINDS.contains(&kind).then_some(kind)
}

/// The move of one race: its race id, the legacy kind and the free kind it moves to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonumentMove {
    pub race: u8,
    pub from: u16,
    pub to: u16,
}

/// One map of the mod that places the legacy kind: where it is and how many specials move.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapMove {
    /// The file on disk.
    pub path: PathBuf,
    /// Its path inside the mod, `/`-separated (`maps/legacy_monument.map`).
    pub relative: String,
    /// How many `0x1E` specials of the legacy kind the map places.
    pub count: usize,
}

/// What the repair would carry out, before anything is touched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepairPlan {
    pub from: u16,
    pub to: u16,
    /// One per race whose `MonumentObject` names the legacy kind — every one moves.
    pub moves: Vec<MonumentMove>,
    /// The mod's maps that place the legacy kind, each with its count.
    pub maps: Vec<MapMove>,
}

impl RepairPlan {
    /// The races as a sentence: "race 7", or "races 7 and 8".
    pub fn races_sentence(&self) -> String {
        let races: Vec<String> = self
            .moves
            .iter()
            .map(|m| format!("race {}", m.race))
            .collect();
        match races.as_slice() {
            [one] => one.clone(),
            [first, second] => format!("{first} and {second}"),
            [first, rest @ ..] => {
                format!("{first}, {}", rest.join(", "))
            }
            [] => String::new(),
        }
    }

    /// What moves, as a sentence's subject: "race 7's monument", or "races 7 and 8's monuments".
    pub fn monuments_sentence(&self) -> String {
        let races = self.races_sentence();
        if self.moves.len() == 1 {
            format!("{races}'s monument")
        } else {
            format!("{races}' monuments")
        }
    }
}

/// The kinds of the mod's own `script/sql_object.lua`, when it carries one: they are drawn
/// kinds too, so a free monument kind must not take one. A file that does not read is an error:
/// the repair could not move the Lua row either.
fn mod_lua_row_keys(mod_dir: &Path) -> Result<std::collections::BTreeSet<u16>, String> {
    let path = mod_dir.join(crate::luadata::sources::SQL_OBJECT);
    let Some(bytes) = crate::staged::read(&path) else {
        return Ok(std::collections::BTreeSet::new());
    };
    let table = value_table(&path, &bytes)?;
    Ok(table
        .indexed()
        .into_iter()
        .map(|(key, _)| key)
        .filter_map(|key| u16::try_from(key).ok())
        .collect())
}

/// A free kind of [`MOD_MONUMENT_KINDS`]: one the object table does not describe, no race
/// names as its monument (the same rule the wizard's `free_monument` applies) and the mod's own
/// `sql_object.lua` does not carry a row for.
fn free_kind(doc: &TableDoc, lua_taken: &std::collections::BTreeSet<u16>) -> Result<u16, String> {
    let mut taken: std::collections::BTreeSet<u16> = doc
        .keys(OBJECTS)
        .into_iter()
        .filter_map(|key| u16::try_from(key).ok())
        .collect();
    for race in doc.keys(RACE_EXTENSION) {
        if let Some(kind) = doc
            .value_of(RACE_EXTENSION, race, "MonumentObject")
            .and_then(|value| value.as_i64())
            .and_then(|value| u16::try_from(value).ok())
        {
            taken.insert(kind);
        }
    }
    taken.extend(lua_taken.iter().copied());
    let mut kinds: std::ops::RangeInclusive<u16> = MOD_MONUMENT_KINDS;
    kinds
        .find(|kind| !taken.contains(kind))
        .ok_or_else(|| "no free monument object kind in 0x1000..=0x10FF".to_string())
}

/// The move the repair would make, without touching anything: `Err` when this race's monument
/// does not stand in the legacy range, its object row is not part of the mod's data overlay
/// (the editor can only move rows the mod itself carries), or a map of the mod that places the
/// legacy kind cannot be read or written. The plan names every race on the legacy kind and every
/// map that places it.
pub fn plan(doc: &TableDoc, mod_dir: &Path, race: u8) -> Result<RepairPlan, String> {
    let Some(from) = legacy_kind(doc, race) else {
        return Err(format!(
            "race {race}'s monument is not on a legacy object kind (0x400..=0x4FF)"
        ));
    };
    if !doc.row_exists(OBJECTS, i64::from(from)) {
        return Err(format!(
            "the mod's data carries no object row for kind 0x{from:03X}, so there is nothing to \
             move off the shipped library row"
        ));
    }
    let mut moves: Vec<MonumentMove> = Vec::new();
    for other in doc.keys(RACE_EXTENSION) {
        let Ok(other) = u8::try_from(other) else {
            continue;
        };
        if legacy_kind(doc, other) == Some(from) {
            moves.push(MonumentMove {
                race: other,
                from,
                to: 0,
            });
        }
    }
    if moves.is_empty() {
        moves.push(MonumentMove { race, from, to: 0 });
    }
    let to = free_kind(doc, &mod_lua_row_keys(mod_dir)?)?;
    for move_plan in &mut moves {
        move_plan.to = to;
    }
    let maps = plan_maps(mod_dir, from)?;
    Ok(RepairPlan {
        from,
        to,
        moves,
        maps,
    })
}

/// Whether an open map stands in the way of the repair: `Some` sentence naming it when the map
/// the editor holds open is one the move would write (its open copy would write the old kind
/// back). The caller refuses before anything is staged.
pub fn open_map_conflict(plan: &RepairPlan, open: Option<&Path>) -> Option<String> {
    let open = open?;
    plan.maps.iter().find(|map| map.path == open).map(|map| {
        format!(
            "{} is open: close it and run the repair again (the maps and the data move \
                 together)",
            map.relative
        )
    })
}

/// The mod's maps that place `from`, each with its count of specials. A map that cannot be read
/// is named in the error — the repair refuses before anything is staged, never silently skips.
fn plan_maps(mod_dir: &Path, from: u16) -> Result<Vec<MapMove>, String> {
    let mut out = Vec::new();
    for map in crate::modmaps::list(mod_dir) {
        let count =
            count_specials(&map.path, from).map_err(|why| format!("{}: {why}", map.relative))?;
        if count == 0 {
            continue;
        }
        // A map that cannot be written would stop the swap halfway; refuse now, before anything
        // is staged.
        match std::fs::OpenOptions::new().write(true).open(&map.path) {
            Ok(file) => drop(file),
            Err(why) => {
                return Err(format!(
                    "{}: the map cannot be written ({why}); nothing was changed",
                    map.relative
                ))
            }
        }
        out.push(MapMove {
            path: map.path,
            relative: map.relative,
            count,
        });
    }
    Ok(out)
}

/// How many `0x1E` specials of `kind` the map places.
fn count_specials(path: &Path, kind: u16) -> Result<usize, String> {
    let map = MapDocument::load(path).map_err(|e| format!("the map does not read: {e}"))?;
    Ok(map
        .views
        .specials
        .iter()
        .filter(|special| special.special_type == kind)
        .count())
}

/// The whole repair as one operation, from a plan the caller already showed: the maps, the mod's
/// `sql_object.lua` and the data are staged first and swapped in together, and only then the
/// document takes the data half folded into its undo states (`TableDoc::fold_saved`). A failure
/// before the swap changes nothing — the document included; a failure during the swap puts the
/// files already written back, and the document with them (it never folded). Returns the
/// notice's lines.
pub fn run(doc: &mut TableDoc, mod_dir: &Path, plan: &RepairPlan) -> Result<Vec<String>, String> {
    let (from, to) = (plan.from, plan.to);
    // A mod whose own `sql_object.lua` carries the overwritten row needs the shipped library's
    // row to put back, and that file is the install's: without the install the data would move
    // while the mod's Lua keeps the monument on the shipped row. Refuse before anything is
    // staged (a mod without its own file has no Lua half, and skips it as before).
    if super::artifacts::install_root(doc).is_none()
        && crate::staged::read(&mod_dir.join(crate::luadata::sources::SQL_OBJECT)).is_some()
    {
        return Err(format!(
            "the mod carries its own {}, and the install the shipped library's row is read from \
             cannot be found; set the game install and run the repair again",
            crate::luadata::sources::SQL_OBJECT
        ));
    }
    // Every output's bytes first: a failure here has touched nothing.
    let mut outputs: Vec<Output> = Vec::new();
    for map in &plan.maps {
        if let Some(bytes) = map_bytes(&map.path, from, to)? {
            outputs.push(Output::new(&map.path, bytes));
        }
    }
    if let Some(install) = super::artifacts::install_root(doc) {
        if let Some((path, bytes)) = lua_bytes(&install, mod_dir, from, to)? {
            outputs.push(Output::new(&path, bytes));
        }
    }
    let lua_moved = outputs.iter().any(|output| {
        output
            .path
            .file_name()
            .is_some_and(|name| name == "sql_object.lua")
    });
    if let Some(bytes) = outlines_bytes(mod_dir, from, to)? {
        outputs.push(Output::new(
            &mod_dir
                .join("data")
                .join(format!("{}.json", OBJECT_OUTLINES)),
            bytes,
        ));
    }
    // The data half's edits, computed without touching the document: the fold waits for the
    // swap, so a failed write leaves the document (its saved state and its undo states) as it
    // was, saying exactly what the files on disk — which the failed swap put back — say.
    let (edits, dropped) = move_edits(doc, plan)?;
    // The data files, merged the way the Save merges them (the keys this document owns replace
    // the file's), plus the legacy key's shadow taken out of the file; then swapped in together.
    for chunk in [OBJECTS, RACE_EXTENSION] {
        for (path, bytes) in data_outputs(doc, mod_dir, chunk, plan, &edits, &dropped)? {
            outputs.push(match bytes {
                Some(bytes) => Output::new(&path, bytes),
                None => Output::remove(&path),
            });
        }
    }
    swap_in(&outputs)?;
    // The swap succeeded: now the document takes the data half, folded into its undo states
    // (no undo step: the files went with it, as the confirmation says).
    apply(doc, &edits, &dropped);
    Ok(notice_lines(plan, lua_moved))
}

/// The data file of `chunk` after the move: the file's rows (as the editor sees them) minus the
/// legacy key's shadow, plus every key this document owns after the fold. `None` bytes remove
/// the file (an empty overlay). Returned as at most one `(path, bytes)`.
fn data_outputs(
    doc: &TableDoc,
    mod_dir: &Path,
    chunk: u16,
    plan: &RepairPlan,
    edits: &DocEdits,
    dropped: &[(u16, i64)],
) -> Result<crate::dbedit::overlay::OverlayTexts, String> {
    let path = mod_dir
        .join(sf_mod::OVERLAY_DIR)
        .join(sf_mod::TextOverlay::file_name(chunk));
    let mut all = match crate::staged::read(&path) {
        Some(bytes) => crate::dbedit::overlay::import_overlay(chunk, &bytes)
            .map_err(|e| format!("{}: {e}; the file was left as it was", path.display()))?,
        None => DocEdits::default(),
    };
    all.rows.remove(&(chunk, i64::from(plan.from)));
    all.row_sets.remove(&(chunk, i64::from(plan.from)));
    // The document's edits of `chunk` as the fold would leave them, computed instead of read
    // back: the document folds only after the swap succeeded.
    let mut after = doc.edits_of(chunk);
    fold_edits(&mut after, chunk, edits, dropped);
    for (key, row) in &after.rows {
        all.row_sets.remove(key);
        all.rows.insert(*key, row.clone());
    }
    for (key, rows) in &after.row_sets {
        all.rows.remove(key);
        all.row_sets.insert(*key, rows.clone());
    }
    Ok(match crate::dbedit::overlay::overlay_json(&all, chunk) {
        Some(json) => vec![(path, Some(json.into_bytes()))],
        None => vec![(path, None)],
    })
}

/// One fold's keys and rows applied to one table's edit set (`TableDoc::fold_saved`'s fold,
/// scoped to `chunk`): `dropped`'s keys of the table out, `edits`' rows of the table in.
fn fold_edits(set: &mut DocEdits, chunk: u16, edits: &DocEdits, dropped: &[(u16, i64)]) {
    for (dropped_chunk, key) in dropped {
        if *dropped_chunk == chunk {
            set.rows.remove(&(*dropped_chunk, *key));
            set.row_sets.remove(&(*dropped_chunk, *key));
        }
    }
    for ((edit_chunk, key), row) in &edits.rows {
        if *edit_chunk == chunk {
            set.rows.insert((*edit_chunk, *key), row.clone());
        }
    }
    for ((edit_chunk, key), rows) in &edits.row_sets {
        if *edit_chunk == chunk {
            set.row_sets.insert((*edit_chunk, *key), rows.clone());
        }
    }
}

/// One file the repair writes, with the bytes it replaces (a file the swap takes away carries
/// `before` too, so a failure during the swap puts it back).
struct Output {
    path: PathBuf,
    bytes: Option<Vec<u8>>,
    before: Option<Vec<u8>>,
}

impl Output {
    fn new(path: &Path, bytes: Vec<u8>) -> Self {
        Output {
            path: path.to_path_buf(),
            before: crate::staged::read(path),
            bytes: Some(bytes),
        }
    }

    fn remove(path: &Path) -> Self {
        Output {
            path: path.to_path_buf(),
            before: crate::staged::read(path),
            bytes: None,
        }
    }
}

/// Swap the staged outputs in, all of them: each write is a temporary file renamed over the old
/// one. A write that fails puts every file already swapped back to its bytes, so a failure
/// leaves everything byte-identical. A staged entry an older edit left for these paths is
/// dropped: the files are written, and Save must not write the older bytes over them.
fn swap_in(outputs: &[Output]) -> Result<(), String> {
    let mut done: Vec<&Output> = Vec::new();
    for output in outputs {
        let result = match &output.bytes {
            Some(bytes) => crate::staged::write_now(&output.path, bytes),
            None => match std::fs::remove_file(&output.path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    Err(format!("{}: {e}", output.path.display()))
                }
                _ => Ok(()),
            },
        };
        match result {
            Ok(()) => done.push(output),
            Err(why) => {
                for written in done {
                    match &written.before {
                        Some(bytes) => {
                            let _ = crate::staged::write_now(&written.path, bytes);
                        }
                        None => {
                            let _ = std::fs::remove_file(&written.path);
                        }
                    }
                }
                return Err(why);
            }
        }
    }
    for output in outputs {
        if let Some(bytes) = &output.bytes {
            if crate::staged::holds(&output.path) {
                let _ = crate::staged::revert(&output.path, Some(bytes));
            }
        }
    }
    Ok(())
}

/// The notice's lines: the races' move, the Lua row's move, and every map's count.
fn notice_lines(plan: &RepairPlan, lua_moved: bool) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(format!(
        "{} moved from the shipped object row 0x{from:03X} to the free mod kind 0x{to:03X}",
        plan.monuments_sentence(),
        from = plan.from,
        to = plan.to,
    ));
    if lua_moved {
        lines.push(format!(
            "{}: the shipped row 0x{from:03X} shows again, the monument's meshes moved to \
             0x{to:03X}",
            crate::luadata::sources::SQL_OBJECT,
            from = plan.from,
            to = plan.to,
        ));
    }
    for map in &plan.maps {
        lines.push(format!(
            "{}: {count} monument{} moved to the new object kind 0x{to:03X}",
            map.relative,
            crate::ui::widgets::plural_suffix(map.count),
            count = map.count,
            to = plan.to,
        ));
    }
    lines
}

/// The data half of the move, as the edits the document folds in, computed **without touching
/// the document**: the object row re-keyed and every race row's `MonumentObject` that names the
/// legacy kind moved with it, with the keys the fold drops. `run` folds these only after its
/// swap succeeded (`TableDoc::fold_saved`), so a failed write leaves the document as it was.
fn move_edits(doc: &TableDoc, plan: &RepairPlan) -> Result<(DocEdits, Vec<(u16, i64)>), String> {
    let (from, to) = (i64::from(plan.from), i64::from(plan.to));
    // The new row carries the values the mod's monument row held, its ObjectID naming the new
    // kind.
    let identity = doc
        .identity(OBJECTS)
        .ok_or_else(|| format!("table {OBJECTS} has no identity column"))?
        .to_string();
    let fields: Vec<String> = doc
        .fields(OBJECTS)
        .iter()
        .map(|f| f.name.to_string())
        .collect();
    let mut object_row = FieldEdits::new();
    object_row.insert(identity, serde_json::Value::from(to));
    for name in &fields {
        if Some(name.as_str()) == doc.identity(OBJECTS) {
            continue;
        }
        if let Some(value) = doc.value_of(OBJECTS, from, name) {
            object_row.insert(name.clone(), value);
        }
    }
    object_row.insert("ObjectID".to_string(), serde_json::Value::from(to));
    let mut edits = DocEdits::default();
    edits.rows.insert((OBJECTS, to), object_row);
    // The race rows keep every edit they already carry: only the `MonumentObject` field moves,
    // the way a `set_field` would merge it (a row's other edits — the headquarters' sizes, the
    // rune race — must survive the move).
    let race_edits = doc.edits_of(RACE_EXTENSION);
    for move_plan in &plan.moves {
        let mut race_row = race_edits
            .rows
            .get(&(RACE_EXTENSION, i64::from(move_plan.race)))
            .cloned()
            .unwrap_or_default();
        race_row.insert("MonumentObject".to_string(), serde_json::Value::from(to));
        edits
            .rows
            .insert((RACE_EXTENSION, i64::from(move_plan.race)), race_row);
    }
    let dropped = vec![
        (OBJECTS, i64::from(plan.from)),
        (OBJECT_OUTLINES, i64::from(plan.from)),
    ];
    Ok((edits, dropped))
}

/// The document takes the move: the data half folded into its undo states (the files went with
/// them, so no undo may go back behind the move); no History step is committed. The outlines
/// are not the document's: the mod's `data/2057.json` overlay is an `outline_sets` file the
/// document does not track, so [`outlines_bytes`] moves it.
fn apply(doc: &mut TableDoc, edits: &DocEdits, dropped: &[(u16, i64)]) {
    doc.fold_saved(edits, dropped);
}

/// The mod's `data/2057.json` after the move: the monument's outline set (the old editor wrote
/// it at the legacy key) re-keyed to the new kind, so the moved monument keeps its footprint and
/// the shipped library's outline shows at the legacy key again. `None` when the mod carries no
/// outline overlay or none at the legacy key (the shipped outlines were never shadowed).
fn outlines_bytes(mod_dir: &Path, from: u16, to: u16) -> Result<Option<Vec<u8>>, String> {
    let path = mod_dir
        .join("data")
        .join(format!("{}.json", OBJECT_OUTLINES));
    let Some(bytes) = crate::staged::read(&path) else {
        return Ok(None);
    };
    let mut json: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("{}: does not read as JSON: {e}", path.display()))?;
    let Some(sets) = json.get_mut("outline_sets").and_then(|s| s.as_array_mut()) else {
        return Ok(None);
    };
    if sets
        .iter()
        .any(|set| set.get("key").and_then(|k| k.as_i64()) == Some(i64::from(to)))
    {
        return Err(format!(
            "{}: the mod's outlines already carry a set at the new kind 0x{to:03X}; move it \
             aside first",
            path.display()
        ));
    }
    let mut moved = false;
    for set in sets.iter_mut() {
        if set.get("key").and_then(|k| k.as_i64()) == Some(i64::from(from)) {
            set["key"] = serde_json::Value::from(i64::from(to));
            moved = true;
        }
    }
    if !moved {
        return Ok(None);
    }
    let text = serde_json::to_string_pretty(&json)
        .map_err(|e| format!("{}: does not write as JSON: {e}", path.display()))?;
    Ok(Some(text.into_bytes()))
}

/// The mod's own `script/sql_object.lua` after the move, or `None` when there is nothing to
/// move: the mod has no own file (the shipped library's row was never shadowed by it), or its
/// row at the legacy key already is the shipped one (the monument never had meshes there —
/// the data half still moves). The monument's Lua row (the old editor wrote it at the legacy
/// key) moves to the new key, and the shipped library's row is written back at the legacy key.
fn lua_bytes(
    install: &Path,
    mod_dir: &Path,
    from: u16,
    to: u16,
) -> Result<Option<(PathBuf, Vec<u8>)>, String> {
    let path = mod_dir.join(crate::luadata::sources::SQL_OBJECT);
    let Some(bytes) = crate::staged::read(&path) else {
        return Ok(None);
    };
    let relative = crate::luadata::sources::SQL_OBJECT;
    let root = crate::luadata::sources::root(install);
    let shipped_path = root.join(relative);
    let shipped_bytes = crate::staged::read(&shipped_path)
        .ok_or_else(|| format!("{}: cannot be read", shipped_path.display()))?;
    let table = value_table(&path, &bytes)?;
    let shipped = value_table(&shipped_path, &shipped_bytes)?;
    let Some(monument) = table.get_index(i64::from(from)).cloned() else {
        return Ok(None);
    };
    let Some(shipped_row) = shipped.get_index(i64::from(from)).cloned() else {
        return Err(format!(
            "the shipped {relative} has no row {} to put back",
            i64::from(from)
        ));
    };
    if monument == shipped_row {
        return Ok(None);
    }
    let patched = super::artifacts::patch_rows(
        relative,
        &bytes,
        &[(i64::from(from), shipped_row), (i64::from(to), monument)],
    )?;
    Ok(Some((path, patched)))
}

/// A Lua source table read as rows, naming the file a failure is about.
fn value_table(path: &Path, bytes: &[u8]) -> Result<crate::luadata::value::Table, String> {
    if bytes.first() == Some(&0x1b) {
        return Err(format!(
            "{} is compiled Lua; a move needs source text",
            path.display()
        ));
    }
    crate::luadata::value::read(&path.to_string_lossy(), bytes)
}

/// One map's bytes after the move, or `None` when it no longer places the legacy kind (the plan
/// counted it, so a changed file is an error the caller refuses on, not a silent skip).
pub fn map_bytes(path: &Path, from: u16, to: u16) -> Result<Option<Vec<u8>>, String> {
    let map = MapDocument::load(path).map_err(|e| format!("the map does not read: {e}"))?;
    let Some(chunk) = map
        .chunks
        .iter()
        .find(|c| c.base_id == sf_map::CHUNK_SPECIAL)
    else {
        return Err("the map has no specials chunk".to_string());
    };
    // The specials' payload is the records' bytes, 9 B each: the packed cell pair, the object
    // word, and two unestablished words. Only the object word changes. The patched payload is
    // the edit's own copy: the document stays as it was read, so the writer's unchanged check
    // (a payload the source already carries writes nothing) sees a real edit.
    let mut payload = chunk.payload.clone();
    if payload.len() % 9 != 0 {
        return Err(format!(
            "the specials chunk is {} bytes, not a multiple of the 9-byte record",
            payload.len()
        ));
    }
    let mut count = 0usize;
    for record in payload.chunks_mut(9) {
        // The record is 9 bytes (checked above), so the object word and its slice are there.
        let word = match (record.get(4), record.get(5)) {
            (Some(&lo), Some(&hi)) => u16::from_le_bytes([lo, hi]),
            _ => continue,
        };
        if word == from {
            if let Some(at) = record.get_mut(4..6) {
                at.copy_from_slice(&to.to_le_bytes());
            }
            count += 1;
        }
    }
    if count == 0 {
        return Err("the map no longer places the old kind; run the check again".to_string());
    }
    let edit = ChunkEdit::Replace {
        id: chunk.id,
        from_version: chunk.version,
        version: chunk.version,
        payload,
        compressed: chunk.flags & 1 == 1,
    };
    let source = std::fs::read(path).map_err(|e| format!("the map could not be read: {e}"))?;
    let writer = sf_map::MapWriter::new(&map);
    let (bytes, _) = writer
        .write_with_chunks(&source, &[], &[edit])
        .map_err(|e| format!("the map could not be written: {e}"))?;
    Ok(Some(bytes))
}

/// The mesh stems of the mod's `sql_object.lua` rows at the water reed's key `0x400` and at the
/// race's monument kind, `0x400=stem,stem` per kind — the repair scenario's probe of what the
/// two keys draw (FACTION-01-6): before the repair the reed's key draws the monument, after it
/// the reed draws again and the new kind carries the monument's meshes.
pub(crate) fn model_sentence(doc: &TableDoc, mod_dir: &Path, race: u8) -> Result<String, String> {
    let path = mod_dir.join(crate::luadata::sources::SQL_OBJECT);
    let bytes =
        crate::staged::read(&path).ok_or_else(|| format!("{}: cannot be read", path.display()))?;
    let table = value_table(&path, &bytes)?;
    let mut kinds = vec![0x400_u16];
    if let Some(kind) = doc
        .value_of(RACE_EXTENSION, i64::from(race), "MonumentObject")
        .and_then(|value| value.as_i64())
        .and_then(|value| u16::try_from(value).ok())
    {
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    let mut out = Vec::new();
    for kind in kinds {
        let meshes = table
            .get_index(i64::from(kind))
            .and_then(|row| row.as_table())
            .map(|row| crate::luadata::value::row_meshes(row).join(","))
            .unwrap_or_default();
        out.push(format!("0x{kind:03X}={meshes}"));
    }
    Ok(out.join(" "))
}

/// The legacy-faction fixture mod, built at run time from the install under `target/` and never
/// committed (its Lua rows, its data rows and its texts are the game's, so committing them would
/// commit game data). The builder plays the old editor on a fresh build of the Undead example
/// (from the committed recipe `examples/undead-faction/recipe.json`, an authored mod whose
/// monument stands on the editor's new kind
/// `0x1000`): it re-keys the monument to the legacy kind `0x400` — the data row, the `2057`
/// outlines, the race row, and the mod's own `sql_object.lua`, whose shipped row `[1024]` (the
/// water reed) the monument's mesh row overwrites, with nothing at `0x1000` afterwards. A map of
/// the mod places the monument; a copy of a shipped map outside the mod places the reed's kind,
/// so the shadowing shows on a map that is not the mod's own.
///
/// Generator command (the scenario header names it):
/// `cargo test -p editor --bin editor generate_legacy_faction_fixture -- --ignored --nocapture`.
#[cfg(test)]
pub(crate) mod fixture {
    use crate::dbedit::model::TableDoc;
    use std::path::{Path, PathBuf};

    /// The folder the scenario's fixture builds into: the mod at `undead/`, the shipped map's
    /// reed copy at `reed/` (outside the mod: the repair moves only the mod's own maps).
    pub fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/editor176/legacy-faction")
    }

    /// The mod folder itself: the project the scenario opens.
    pub fn mod_dir() -> PathBuf {
        root().join("undead")
    }

    pub fn project_file() -> PathBuf {
        mod_dir().join("undead.sfedit")
    }

    /// The mod's map that places the monument at the legacy kind.
    pub fn monument_map() -> PathBuf {
        mod_dir().join("maps").join("legacy_monument.map")
    }

    /// A shipped map's copy that places the water reed's kind (`0x400`): before the repair it
    /// draws as the mod's monument (the mod's `sql_object.lua` shadows the shipped row), after
    /// the repair it draws as the reed again.
    pub fn reed_map() -> PathBuf {
        root().join("reed").join("reeds.map")
    }

    /// The legacy kind the fixture's monument stands on (the old editor's first mod range).
    pub const LEGACY_KIND: u16 = 0x400;

    /// The new kind the example mod's monument stands on before the builder damages it.
    pub const NEW_KIND: u16 = 0x1000;

    /// Build the fixture at [`root`], from `SPELLFORCE_INSTALL` and `SPELLFORCE_CORPUS`.
    /// `force` rebuilds; otherwise an intact one is reused. `Err` when the install or the
    /// corpus is absent or the build fails (named, never silently: a scenario that opens a
    /// half-built fixture must say why it is not there).
    pub fn build(force: bool) -> Result<PathBuf, String> {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL") else {
            return Err("SPELLFORCE_INSTALL is absent".to_string());
        };
        let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS") else {
            return Err("SPELLFORCE_CORPUS is absent".to_string());
        };
        if !force
            && project_file().is_file()
            && monument_map().is_file()
            && reed_map().is_file()
            && mod_dir().join("script/sql_object.lua").is_file()
        {
            return Ok(mod_dir());
        }
        build_at(&root(), Path::new(&install), Path::new(&corpus))
    }

    /// Build the fixture into `root` (the mod at `root/undead`), from the given install and
    /// corpus. The unit tests build their own copy, so a test never reads another's folder.
    pub fn build_at(root: &Path, install: &Path, corpus: &Path) -> Result<PathBuf, String> {
        let mod_dir = root.join("undead");
        let _ = std::fs::remove_dir_all(root);
        // The example mod, built at run time from the committed recipe and the install (an
        // authored mod whose monument stands on the editor's new kind `0x1000`).
        crate::faction::undead_example::build(install, &mod_dir)
            .map_err(|e| format!("the Undead example does not build: {e}"))?;
        // The document over the install and the example's overlays, so the checks read the mod
        // as the editor would.
        let mut doc = TableDoc::load_install(install)
            .map_err(|e| format!("the install does not read: {e}"))?;
        crate::dbedit::overlay::read_changes(&mut doc, &mod_dir)
            .map_err(|e| format!("the example's overlays do not read: {e}"))?;
        let monument = doc
            .value_of(crate::faction::model::RACE_EXTENSION, 7, "MonumentObject")
            .and_then(|value| value.as_i64())
            .and_then(|value| u16::try_from(value).ok())
            .filter(|kind| *kind == NEW_KIND)
            .ok_or_else(|| "the example's monument is not on the new kind 0x1000".to_string())?;
        damage(&mod_dir, monument, install)?;
        write_maps(root, corpus)?;
        Ok(mod_dir)
    }

    /// The old editor's damage, from the example's fresh copy: the monument moves back to the
    /// legacy kind everywhere, and the mod's own `sql_object.lua` becomes the shipped library
    /// with the reed's row `[1024]` replaced by the monument's meshes.
    fn damage(mod_dir: &Path, monument: u16, install: &Path) -> Result<(), String> {
        let legacy = i64::from(LEGACY_KIND);
        // The data row: the monument's 2050 row at the legacy key.
        let path = mod_dir.join("data").join("2050.json");
        let mut json: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?,
        )
        .map_err(|e| format!("{}: {e}", path.display()))?;
        let rows = json
            .get_mut("rows")
            .and_then(|rows| rows.as_array_mut())
            .ok_or_else(|| format!("{}: no rows array", path.display()))?;
        let mut moved = false;
        for row in rows
            .iter_mut()
            .filter(|row| row.get("key").and_then(|k| k.as_i64()) == Some(i64::from(monument)))
        {
            row["key"] = serde_json::Value::from(legacy);
            row["fields"]["ObjectID"] = serde_json::Value::from(legacy);
            moved = true;
        }
        if !moved {
            return Err(format!(
                "{}: the monument's row {} is not there",
                path.display(),
                i64::from(monument)
            ));
        }
        std::fs::write(
            &path,
            serde_json::to_string_pretty(&json).unwrap_or_default(),
        )
        .map_err(|e| format!("{}: {e}", path.display()))?;
        // The outlines: the monument's outline set at the legacy key.
        let path = mod_dir.join("data").join("2057.json");
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut json: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let sets = json
            .get_mut("outline_sets")
            .and_then(|s| s.as_array_mut())
            .ok_or_else(|| format!("{}: no outline_sets array", path.display()))?;
        let mut moved = false;
        for set in sets
            .iter_mut()
            .filter(|set| set.get("key").and_then(|k| k.as_i64()) == Some(i64::from(monument)))
        {
            set["key"] = serde_json::Value::from(legacy);
            moved = true;
        }
        if !moved {
            return Err(format!(
                "{}: the monument's outline set {} is not there",
                path.display(),
                i64::from(monument)
            ));
        }
        std::fs::write(
            &path,
            serde_json::to_string_pretty(&json).unwrap_or_default(),
        )
        .map_err(|e| format!("{}: {e}", path.display()))?;
        // The race row names the legacy kind.
        let path = mod_dir.join("data").join("2037.json");
        let mut json: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?,
        )
        .map_err(|e| format!("{}: {e}", path.display()))?;
        let rows = json
            .get_mut("rows")
            .and_then(|rows| rows.as_array_mut())
            .ok_or_else(|| format!("{}: no rows array", path.display()))?;
        for row in rows.iter_mut() {
            row["fields"]["MonumentObject"] = serde_json::Value::from(legacy);
        }
        std::fs::write(
            &path,
            serde_json::to_string_pretty(&json).unwrap_or_default(),
        )
        .map_err(|e| format!("{}: {e}", path.display()))?;
        // The mod's own sql_object.lua: the shipped text with the reed's row replaced by the
        // monument's meshes (the old editor's `ScriptArtifacts::write` at the legacy key), and
        // no row at the new kind anywhere.
        let path = mod_dir.join("script/sql_object.lua");
        let written = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let table = super::value_table(&path, &written)?;
        let Some(monument_row) = table.get_index(i64::from(monument)).cloned() else {
            return Err(format!(
                "{}: the monument's Lua row {} is not there",
                path.display(),
                i64::from(monument)
            ));
        };
        let root = crate::luadata::sources::root(install);
        let shipped_path = root.join("script/sql_object.lua");
        let shipped =
            std::fs::read(&shipped_path).map_err(|e| format!("{}: {e}", shipped_path.display()))?;
        let patched = super::super::artifacts::patch_rows(
            crate::luadata::sources::SQL_OBJECT,
            &shipped,
            &[(legacy, monument_row)],
        )?;
        std::fs::write(&path, patched).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(())
    }

    /// The mod's map that places the monument at the legacy kind, and — outside the mod — a
    /// shipped map's copy that places the reed's kind. Both are the corpus map with one
    /// monument special re-keyed, as a mod made with the old editor range carries.
    fn write_maps(root: &Path, corpus: &Path) -> Result<(), String> {
        let source = corpus
            .join("map")
            .join("lanfreegame")
            .join("Coop_02_light.map");
        let bytes = std::fs::read(&source).map_err(|e| format!("{}: {e}", source.display()))?;
        let (patched, cell, monuments) = patched_map(&bytes, LEGACY_KIND)
            .ok_or_else(|| format!("{}: places no monument special", source.display()))?;
        println!(
            "fixture map: the re-keyed monument special sits at cell {},{} (the map holds {} \
             monument specials)",
            cell.0, cell.1, monuments
        );
        let monument_map = root.join("undead").join("maps").join("legacy_monument.map");
        std::fs::create_dir_all(monument_map.parent().unwrap_or(root))
            .map_err(|e| format!("{}: {e}", monument_map.display()))?;
        std::fs::write(&monument_map, &patched)
            .map_err(|e| format!("{}: {e}", monument_map.display()))?;
        let reed = root.join("reed").join("reeds.map");
        std::fs::create_dir_all(reed.parent().unwrap_or(root))
            .map_err(|e| format!("{}: {e}", reed.display()))?;
        std::fs::write(&reed, &patched).map_err(|e| format!("{}: {e}", reed.display()))?;
        Ok(())
    }

    /// The corpus map's bytes with one monument special (`0x303`) re-keyed to `kind`: the
    /// monument nearest the first start point, so the drawn object stands where a map opens.
    /// Returns the patched bytes, the re-keyed special's cell and how many monument specials
    /// the map holds (the generator's line names the cell the scenario's captures focus).
    fn patched_map(bytes: &[u8], kind: u16) -> Option<(Vec<u8>, (u16, u16), usize)> {
        let mut map = sf_map::MapDocument::parse(bytes).ok()?;
        let markers = map
            .views
            .lightmap
            .as_ref()
            .and_then(|lightmap| lightmap.markers.as_ref())?;
        let seat = *markers.seats().first()?;
        let chunk = map
            .chunks
            .iter_mut()
            .find(|c| c.base_id == sf_map::CHUNK_SPECIAL)?;
        let mut best: Option<(u32, usize)> = None;
        for (index, record) in chunk.payload.chunks(9).enumerate() {
            let (Some(lo), Some(hi)) = (record.get(4), record.get(5)) else {
                continue;
            };
            if u16::from_le_bytes([*lo, *hi]) != 0x303 {
                continue;
            }
            // The views' placements unpack the record's packed cell pair; the nearest special
            // is matched through them (the wizard's own fixture picks the same way).
            let Some(placement) = map
                .views
                .specials
                .get(index)
                .filter(|special| special.special_type == 0x303)
            else {
                continue;
            };
            let distance = u32::from(placement.id_low.abs_diff(seat.x)).pow(2)
                + u32::from(placement.id_high.abs_diff(seat.y)).pow(2);
            if best.is_none_or(|(best_distance, _)| distance < best_distance) {
                best = Some((distance, index));
            }
        }
        let (_, index) = best?;
        let record = chunk.payload.get_mut(index * 9..index * 9 + 6)?;
        record[4..6].copy_from_slice(&kind.to_le_bytes());
        let cell = map
            .views
            .specials
            .get(index)
            .map(|s| (s.id_low, s.id_high))
            .unwrap_or((0, 0));
        let monuments = map
            .views
            .specials
            .iter()
            .filter(|s| sf_game::rts::objects::special_kind(s.special_type))
            .count();
        Some((map.encode(), cell, monuments))
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::permissions_set_readonly_false
    )]

    use super::super::model::Faction;
    use super::super::rules::RuleSet;
    use super::*;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    /// The legacy-faction fixture mod in a test's own folder under the temp dir, built from the
    /// install and the corpus (never committed). Skipped when either is absent. The builder
    /// plays the old editor: the copied race's monument stands on the shipped object-library
    /// row 0x400 (the water reed), the mod's own `sql_object.lua` has the reed's row replaced
    /// by the monument's meshes, and nothing sits at a `0x1000..` kind.
    fn fixture(name: &str) -> Option<(PathBuf, PathBuf)> {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is absent");
            return None;
        };
        let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS") else {
            println!("skip: SPELLFORCE_CORPUS is absent");
            return None;
        };
        let root = std::env::temp_dir().join(format!(
            "openforce-monument-repair-{name}-{}",
            std::process::id()
        ));
        match fixture::build_at(&root, Path::new(&install), Path::new(&corpus)) {
            Ok(mod_dir) => Some((mod_dir, root)),
            Err(why) => {
                println!("skip: the fixture does not build: {why}");
                None
            }
        }
    }

    /// The document the fixture project produces: the install's tables plus the fixture's
    /// overlays read in.
    fn legacy_doc(mod_dir: &Path) -> Option<TableDoc> {
        let install = std::env::var_os("SPELLFORCE_INSTALL")?;
        let mut doc = TableDoc::load_install(Path::new(&install)).ok()?;
        crate::dbedit::overlay::read_changes(&mut doc, mod_dir).ok()?;
        Some(doc)
    }

    fn monument_item(doc: &TableDoc) -> super::super::rules::ChecklistItem {
        RuleSet::default_rules()
            .evaluate(&Faction::load(doc, 7).unwrap(), doc)
            .items
            .into_iter()
            .find(|item| item.id == "faction.monument")
            .expect("the monument rule runs")
    }

    /// Every file of the folder, as its bytes, for the byte-identical checks.
    fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut out = BTreeMap::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(folder) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&folder) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if let Ok(bytes) = std::fs::read(&path) {
                    out.insert(path.strip_prefix(dir).unwrap_or(&path).to_path_buf(), bytes);
                }
            }
        }
        out
    }

    /// The whole repair, from a plan: a real legacy mod's monument moves off the shipped
    /// library row everywhere — the data row, the race row, the mod's own `sql_object.lua` (the
    /// shipped row back at `[1024]`, the monument's meshes at the new key), the `2057` outlines
    /// and the mod's own maps — and the files are written at once: nothing waits for Save, and
    /// no undo state goes back behind the move.
    #[test]
    fn the_monument_moves_off_the_library_row_in_one_operation() {
        let Some((mod_dir, root)) = fixture("move") else {
            println!("skip: SPELLFORCE_INSTALL or SPELLFORCE_CORPUS is absent");
            return;
        };
        let mut doc = legacy_doc(&mod_dir).expect("the fixture's document reads");
        // Before: the rule names the overwritten library row, and the dock row carries the Fix.
        let item = monument_item(&doc);
        assert!(!item.passed);
        assert!(item.message.contains("FACTION-01-6"), "{}", item.message);
        let rows = super::super::rules::problems(&doc);
        assert!(
            rows.iter()
                .any(|row| row.fix == Some(crate::ui::problems::Fix::RepairMonument { race: 7 })),
            "the legacy monument's dock row carries the repair: {rows:?}"
        );
        // The mod's own sql_object.lua has the real damage: [1024] carries the monument's
        // meshes, nothing sits at 0x1000.
        let lua = mod_dir.join("script/sql_object.lua");
        let before_table = value_table(&lua, &std::fs::read(&lua).unwrap()).unwrap();
        let before_meshes = before_table
            .get_index(i64::from(fixture::LEGACY_KIND))
            .and_then(|row| row.as_table())
            .map(|row| crate::luadata::value::row_meshes(row).join(","))
            .unwrap_or_default();
        assert!(
            before_meshes.contains("building_darkelf_monument_main"),
            "the shipped row [0x400] is overwritten: {before_meshes}"
        );
        assert!(
            before_table.get_index(0x1000).is_none(),
            "nothing at 0x1000"
        );

        // The plan: race 7, the legacy kind, the first free mod kind, and the mod's map that
        // places the monument.
        let plan = plan(&doc, &mod_dir, 7).expect("the legacy monument plans");
        assert_eq!(plan.moves.len(), 1, "one race on the legacy kind");
        assert_eq!((plan.moves[0].race, plan.from), (7, 0x400));
        assert_eq!(plan.to, 0x1000, "the first free mod kind");
        assert_eq!(plan.maps.len(), 1, "the mod's map places it");
        assert_eq!(plan.maps[0].count, 1);

        // The move, as one operation.
        let lines = run(&mut doc, &mod_dir, &plan).expect("the repair runs");
        assert!(
            lines[0].contains("moved from the shipped object row 0x400"),
            "{lines:?}"
        );

        // The document: the race row names the new kind, the moved row carries the old row's
        // values and the new ObjectID, and the shipped library row is the game's again.
        assert_eq!(
            doc.value_of(RACE_EXTENSION, 7, "MonumentObject")
                .and_then(|value| value.as_i64()),
            Some(i64::from(plan.to))
        );
        assert_eq!(
            doc.value_of(OBJECTS, i64::from(plan.to), "ObjectID"),
            Some(serde_json::Value::from(i64::from(plan.to)))
        );
        assert!(!doc.is_changed(OBJECTS, i64::from(fixture::LEGACY_KIND)));
        // Nothing waits for Save: the operation wrote its files (the maps and the data move
        // together; closing without Save cannot leave one behind).
        assert!(!doc.has_unsaved(), "the repair's files are written");

        // The mod's own sql_object.lua: [0x400] is the shipped row again, [0x1000] the
        // monument's meshes.
        let after_table = value_table(&lua, &std::fs::read(&lua).unwrap()).unwrap();
        let install = std::env::var_os("SPELLFORCE_INSTALL").unwrap();
        let shipped =
            crate::luadata::sources::root(Path::new(&install)).join("script/sql_object.lua");
        let shipped_table = value_table(&shipped, &std::fs::read(&shipped).unwrap()).unwrap();
        assert_eq!(
            after_table.get_index(i64::from(fixture::LEGACY_KIND)),
            shipped_table.get_index(i64::from(fixture::LEGACY_KIND)),
            "[0x400] is the shipped row again"
        );
        let moved_row = after_table
            .get_index(i64::from(plan.to))
            .and_then(|row| row.as_table())
            .expect("the new key carries the monument's row");
        let meshes = crate::luadata::value::row_meshes(moved_row).join(",");
        assert!(
            meshes.contains("building_darkelf_monument_main"),
            "the monument's meshes moved to the new key: {meshes}"
        );

        // The data files: the new key's row is there, the legacy key's shadow gone.
        let objects = std::fs::read_to_string(mod_dir.join("data/2050.json")).unwrap();
        assert!(objects.contains("\"key\": 4096"), "{objects}");
        assert!(!objects.contains("\"key\": 1024"), "{objects}");
        let races = std::fs::read_to_string(mod_dir.join("data/2037.json")).unwrap();
        assert!(races.contains("\"MonumentObject\": 4096"), "{races}");
        let outlines = std::fs::read_to_string(mod_dir.join("data/2057.json")).unwrap();
        assert!(outlines.contains("\"key\": 4096"), "{outlines}");
        assert!(!outlines.contains("\"key\": 1024"), "{outlines}");

        // The mod's map: its placed monument takes the new kind.
        let map = MapDocument::load(&mod_dir.join("maps/legacy_monument.map")).unwrap();
        let kinds: Vec<u16> = map
            .views
            .specials
            .iter()
            .map(|special| special.special_type)
            .collect();
        assert_eq!(
            kinds.iter().filter(|k| **k == 0x1000).count(),
            1,
            "{kinds:?}"
        );
        assert!(kinds.iter().all(|k| *k != 0x400), "{kinds:?}");

        // No undo state goes back behind the move: undoing everything keeps it.
        while doc.undo() {}
        assert_eq!(
            doc.value_of(RACE_EXTENSION, 7, "MonumentObject")
                .and_then(|value| value.as_i64()),
            Some(i64::from(plan.to)),
            "undo does not cover the repair"
        );

        // After: the rule passes and the dock row carries no repair.
        let item = monument_item(&doc);
        assert!(item.passed, "{}", item.message);
        let rows = super::super::rules::problems(&doc);
        assert!(rows
            .iter()
            .all(|row| row.fix != Some(crate::ui::problems::Fix::RepairMonument { race: 7 })));

        // A reopened project has no monument finding: the files carry the move (the copy's
        // other open kit work — the '(copy)' names and the like — is not the repair's to judge).
        let mut reopened = TableDoc::load_install(Path::new(&install)).unwrap();
        crate::dbedit::overlay::read_changes(&mut reopened, &mod_dir).unwrap();
        let rows = super::super::rules::problems(&reopened);
        assert!(
            rows.iter()
                .all(|row| row.fix != Some(crate::ui::problems::Fix::RepairMonument { race: 7 })),
            "the reopened project has no monument repair offered: {rows:?}"
        );
        assert!(
            monument_item(&reopened).passed,
            "the rule passes on the files"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The live Problems row the editor shows clears when the repair runs: the dock's row is
    /// re-evaluated from the repaired document (the move is not an edit that waits for Save, so
    /// the feed's revision moves with it), and the project's own check — the one the Check mod
    /// button runs on the files — passes afterwards.
    #[test]
    fn the_live_problems_row_clears_and_the_project_check_passes() {
        let Some((mod_dir, root)) = fixture("live") else {
            println!("skip: SPELLFORCE_INSTALL or SPELLFORCE_CORPUS is absent");
            return;
        };
        let install = std::env::var_os("SPELLFORCE_INSTALL").unwrap();
        let mut editor = crate::app::Editor::new();
        editor.path = Some(mod_dir.join("undead.sfedit"));
        let mut doc = TableDoc::load_install(Path::new(&install)).unwrap();
        crate::dbedit::overlay::read_changes(&mut doc, &mod_dir).unwrap();
        editor.data.dbedit.set_doc(doc);
        let now = std::time::Instant::now();
        editor.refresh_problems(now);
        editor.refresh_problems(now + std::time::Duration::from_millis(400));
        let before = editor
            .problems
            .rows_of(crate::ui::problems::Source::Faction);
        assert!(
            before
                .iter()
                .any(|row| row.fix == Some(crate::ui::problems::Fix::RepairMonument { race: 7 })),
            "{before:?}"
        );
        editor.ask_monument_repair(7);
        editor.run_monument_repair(7).expect("the repair runs");
        let later = std::time::Instant::now() + std::time::Duration::from_millis(400);
        editor.refresh_problems(later);
        editor.refresh_problems(later + std::time::Duration::from_millis(400));
        let after = editor
            .problems
            .rows_of(crate::ui::problems::Source::Faction);
        assert!(after.is_empty(), "the live row cleared: {after:?}");
        // The project's check on the written files: no error stands (the example's own
        // warnings — the Lua file's code page, the licence — are not the repair's to judge).
        let report = crate::package::steps::check_project(&mod_dir, Some(Path::new(&install)));
        assert_eq!(
            report
                .report
                .count(crate::package::validate::Severity::Error),
            0,
            "{:?}",
            report.report.findings
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_plan_refuses_a_race_whose_monument_is_not_legacy() {
        let Some((mod_dir, root)) = fixture("refuse") else {
            println!("skip: SPELLFORCE_INSTALL or SPELLFORCE_CORPUS is absent");
            return;
        };
        let doc = legacy_doc(&mod_dir).expect("the fixture's document reads");
        // A shipped race: its monument is the engine's, nothing to move.
        assert!(plan(&doc, &mod_dir, 1).is_err());
        // A race id the data does not carry at all.
        assert!(plan(&doc, &mod_dir, 200).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A map of the mod that cannot be read or written refuses the repair before anything is
    /// staged, and a run whose plan was made before a map went bad writes nothing: every file
    /// of the mod stays byte-identical, the Lua row included.
    #[test]
    fn a_failing_map_leaves_everything_byte_identical() {
        let Some((mod_dir, root)) = fixture("failing") else {
            println!("skip: SPELLFORCE_INSTALL or SPELLFORCE_CORPUS is absent");
            return;
        };
        let mut doc = legacy_doc(&mod_dir).expect("the fixture's document reads");
        let map = mod_dir.join("maps/legacy_monument.map");
        let good = std::fs::read(&map).unwrap();

        // The map does not read: the plan refuses.
        std::fs::write(&map, b"not a map").unwrap();
        let before = snapshot(&root);
        assert!(
            plan(&doc, &mod_dir, 7).is_err(),
            "a map that does not read refuses the plan"
        );
        assert_eq!(snapshot(&root), before, "nothing was staged or written");

        // The map cannot be written: the plan refuses.
        std::fs::write(&map, &good).unwrap();
        let mut permissions = std::fs::metadata(&map).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&map, permissions).unwrap();
        // The probe the plan makes (a write-mode open) fails on a read-only file; the mode is
        // restored right after, so the readonly-false lint's Unix note does not apply.
        let before = snapshot(&root);
        assert!(
            plan(&doc, &mod_dir, 7)
                .err()
                .is_some_and(|e| e.contains("cannot be written")),
            "a read-only map refuses the plan"
        );
        assert_eq!(snapshot(&root), before, "nothing was staged or written");
        let mut permissions = std::fs::metadata(&map).unwrap().permissions();
        permissions.set_readonly(false);
        std::fs::set_permissions(&map, permissions).unwrap();

        // A plan made before the map went bad runs into the failure when it stages the maps:
        // the swap writes nothing, so every file keeps its bytes.
        let plan = plan(&doc, &mod_dir, 7).expect("the legacy monument plans");
        std::fs::write(&map, b"not a map").unwrap();
        let before = snapshot(&root);
        assert!(run(&mut doc, &mod_dir, &plan).is_err(), "the run refuses");
        assert_eq!(
            snapshot(&root),
            before,
            "a failing map leaves everything byte-identical"
        );
        std::fs::write(&map, &good).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A write that fails mid-swap leaves everything as it was: every file byte-identical, and
    /// the document unchanged — the fold waits for the swap (`run` computes the data outputs
    /// without touching the document), so the draft, the saved state, the undo states and race
    /// 7's `MonumentObject` all still say what the files (which the failed swap put back) say.
    #[test]
    fn a_failed_write_leaves_the_document_as_it_was() {
        let Some((mod_dir, root)) = fixture("failed-swap") else {
            println!("skip: SPELLFORCE_INSTALL or SPELLFORCE_CORPUS is absent");
            return;
        };
        let mut doc = legacy_doc(&mod_dir).expect("the fixture's document reads");
        let plan = plan(&doc, &mod_dir, 7).expect("the legacy monument plans");
        // A folder stands where the race extension's overlay goes: the swap writes the maps, the
        // Lua row and the object rows, and fails at `2037.json` — after the first files.
        let races_path = mod_dir.join("data/2037.json");
        let races_bytes = std::fs::read(&races_path).unwrap();
        std::fs::remove_file(&races_path).unwrap();
        std::fs::create_dir(&races_path).unwrap();
        let before = snapshot(&root);
        let (undo, revision) = (doc.can_undo(), doc.revision());
        let monument = doc
            .value_of(RACE_EXTENSION, 7, "MonumentObject")
            .and_then(|value| value.as_i64());

        assert!(run(&mut doc, &mod_dir, &plan).is_err(), "the swap fails");
        assert_eq!(
            snapshot(&root),
            before,
            "every file is byte-identical (the folder included)"
        );
        assert_eq!(
            doc.can_undo(),
            undo,
            "the undo states did not take the move"
        );
        assert_eq!(doc.revision(), revision, "the document did not change");
        assert_eq!(
            doc.value_of(RACE_EXTENSION, 7, "MonumentObject")
                .and_then(|value| value.as_i64()),
            monument,
            "race 7's MonumentObject is unchanged"
        );
        assert!(
            !doc.is_changed(OBJECTS, i64::from(plan.to)),
            "the moved row is not in the draft"
        );
        assert!(
            !doc.has_unsaved(),
            "the document still says what the files on disk say"
        );

        // The folder goes, the file comes back (the fixture's own shape, for the record).
        std::fs::remove_dir(&races_path).unwrap();
        std::fs::write(&races_path, &races_bytes).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A mod that carries its own `sql_object.lua` and whose install cannot be found refuses
    /// before anything is written: the data would move while the mod's file keeps the
    /// overwritten row (the shipped library's row to put back is the install's).
    #[test]
    fn a_missing_install_refuses_a_mod_with_its_own_lua() {
        let Some((mod_dir, root)) = fixture("no-install") else {
            println!("skip: SPELLFORCE_INSTALL or SPELLFORCE_CORPUS is absent");
            return;
        };
        // A document whose install is unknown: the database is loaded from a file no
        // GameData.cff stands above (`install_root` walks the path's parents).
        let install = std::env::var_os("SPELLFORCE_INSTALL").unwrap();
        let cff = [
            Path::new(&install)
                .join("shard0")
                .join("data")
                .join("GameData.cff"),
            Path::new(&install).join("data").join("GameData.cff"),
        ]
        .into_iter()
        .find(|path| path.is_file())
        .expect("the install carries its GameData.cff");
        let loose = std::env::temp_dir().join(format!(
            "openforce-monument-repair-loose-cff-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&loose);
        std::fs::create_dir_all(&loose).unwrap();
        let loose_cff = loose.join("GameData.cff");
        if std::fs::hard_link(&cff, &loose_cff).is_err() {
            std::fs::copy(&cff, &loose_cff).unwrap();
        }
        let database = sf_data::Database::load(&loose_cff).expect("the copy reads");
        let mut doc = TableDoc::new(database);
        crate::dbedit::overlay::read_changes(&mut doc, &mod_dir).unwrap();
        assert!(
            super::super::artifacts::install_root(&doc).is_none(),
            "the test's document has no install to read the shipped row from"
        );

        // The plan itself needs no install (the free kind reads the mod's own rows); the run
        // refuses, and nothing is staged or written.
        let plan = plan(&doc, &mod_dir, 7).expect("the plan needs no install");
        let before = snapshot(&root);
        let err = run(&mut doc, &mod_dir, &plan)
            .expect_err("a mod with its own sql_object.lua and no install refuses");
        assert!(
            err.contains("sql_object.lua") && err.contains("install"),
            "the refusal names the mod's file and the install: {err}"
        );
        assert_eq!(snapshot(&root), before, "nothing was written");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&loose);
    }

    /// An open map of the mod that places the legacy kind stands in the way: the repair refuses
    /// with a sentence that names it, because the open copy would write the old kind back.
    #[test]
    fn an_open_map_refuses_the_repair() {
        let Some((mod_dir, root)) = fixture("open") else {
            println!("skip: SPELLFORCE_INSTALL or SPELLFORCE_CORPUS is absent");
            return;
        };
        let doc = legacy_doc(&mod_dir).expect("the fixture's document reads");
        let plan = plan(&doc, &mod_dir, 7).expect("the legacy monument plans");
        // The mod's monument map is the one that stands in the way.
        let conflict = open_map_conflict(&plan, Some(&plan.maps[0].path));
        assert!(
            conflict
                .as_deref()
                .is_some_and(|s| s.contains("is open") && s.contains("close it")),
            "{conflict:?}"
        );
        // No open map, or a map that is not the repair's to write, do not stand in the way.
        assert_eq!(open_map_conflict(&plan, None), None);
        assert_eq!(
            open_map_conflict(&plan, Some(&root.join("reed/reeds.map"))),
            None,
            "a map outside the mod is not the repair's to write"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Two races of the mod on the same legacy kind move together: the plan names both, and
    /// both race rows take the new kind — the maps' monuments of both races keep their drawing.
    #[test]
    fn two_races_on_the_legacy_kind_move_together() {
        let Some((mod_dir, root)) = fixture("two-races") else {
            println!("skip: SPELLFORCE_INSTALL or SPELLFORCE_CORPUS is absent");
            return;
        };
        let mut doc = legacy_doc(&mod_dir).expect("the fixture's document reads");
        // A second race row of the mod stands on the same legacy kind, as a mod built twice
        // with the old editor range carries.
        doc.add_row(RACE_EXTENSION, 6).unwrap();
        doc.set_field(
            RACE_EXTENSION,
            6,
            "MonumentObject",
            serde_json::Value::from(i64::from(fixture::LEGACY_KIND)),
        )
        .unwrap();
        let plan = plan(&doc, &mod_dir, 7).expect("the legacy monument plans");
        let mut races: Vec<u8> = plan.moves.iter().map(|m| m.race).collect();
        races.sort_unstable();
        assert_eq!(races, vec![6, 7], "both races move");
        assert_eq!(plan.to, 0x1000);
        run(&mut doc, &mod_dir, &plan).expect("the repair runs");
        for race in [6, 7] {
            assert_eq!(
                doc.value_of(RACE_EXTENSION, i64::from(race), "MonumentObject")
                    .and_then(|value| value.as_i64()),
                Some(i64::from(plan.to)),
                "race {race}'s monument moved"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// One map of the mod whose placed monument stands on the legacy kind moves its special to
    /// the new kind; a map without the legacy kind is not part of the plan at all.
    #[test]
    fn the_mods_maps_move_their_monuments() {
        let Some((mod_dir, root)) = fixture("maps") else {
            println!("skip: SPELLFORCE_INSTALL or SPELLFORCE_CORPUS is absent");
            return;
        };
        let doc = legacy_doc(&mod_dir).expect("the fixture's document reads");
        let plan = plan(&doc, &mod_dir, 7).expect("the legacy monument plans");
        assert_eq!(plan.maps.len(), 1);
        let map = &plan.maps[0];
        assert_eq!(map.count, 1);
        let bytes = map_bytes(&map.path, plan.from, plan.to)
            .expect("the map's bytes build")
            .expect("the map places the legacy kind");
        let after = MapDocument::parse(&bytes).unwrap();
        let kinds: Vec<u16> = after
            .views
            .specials
            .iter()
            .map(|special| special.special_type)
            .collect();
        assert_eq!(
            kinds.iter().filter(|k| **k == 0x1000).count(),
            1,
            "{kinds:?}"
        );
        assert!(kinds.iter().all(|k| *k != 0x400), "{kinds:?}");
        // The bytes are only bytes: the plan's read left the file alone.
        assert_eq!(
            std::fs::read(&map.path).unwrap(),
            std::fs::read(mod_dir.join("maps/legacy_monument.map")).unwrap(),
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The fixture mod has the real legacy shape: the shipped library with `[0x400]` replaced
    /// by the monument's row, and nothing at `0x1000`.
    #[test]
    fn the_fixture_has_the_real_legacy_shape() {
        let Some((mod_dir, root)) = fixture("shape") else {
            println!("skip: SPELLFORCE_INSTALL or SPELLFORCE_CORPUS is absent");
            return;
        };
        let lua = mod_dir.join("script/sql_object.lua");
        let table = value_table(&lua, &std::fs::read(&lua).unwrap()).unwrap();
        let reed = table
            .get_index(i64::from(fixture::LEGACY_KIND))
            .and_then(|row| row.as_table())
            .expect("the legacy key carries a row");
        let meshes = crate::luadata::value::row_meshes(reed).join(",");
        assert!(
            meshes.contains("building_darkelf_monument_main"),
            "[0x400] is the monument's row, as the old editor wrote it: {meshes}"
        );
        assert!(
            table.get_index(0x1000).is_none(),
            "nothing sits at the new kind"
        );
        // The shipped file's own [0x400] is the reed, so the fixture's copy differs from it.
        let install = std::env::var_os("SPELLFORCE_INSTALL").unwrap();
        let shipped =
            crate::luadata::sources::root(Path::new(&install)).join("script/sql_object.lua");
        let shipped_table = value_table(&shipped, &std::fs::read(&shipped).unwrap()).unwrap();
        assert_ne!(
            table.get_index(i64::from(fixture::LEGACY_KIND)),
            shipped_table.get_index(i64::from(fixture::LEGACY_KIND)),
            "the reed's row is overwritten"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The fixture's generator (the scenario header names this command).
    #[test]
    #[ignore = "generator: writes target/editor176/legacy-faction for the monument repair's scenario"]
    fn generate_legacy_faction_fixture() {
        match fixture::build(true) {
            Ok(mod_dir) => {
                println!("wrote {}", mod_dir.display());
                println!("reed map: {}", fixture::reed_map().display());
            }
            Err(why) => println!("the fixture does not build: {why}"),
        }
    }
}
