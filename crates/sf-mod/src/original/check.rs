// SPDX-License-Identifier: GPL-3.0-or-later
//! "Works in the original?": one rule per row of `docs/MODDING-COMPAT.md` that the mod folder
//! decides. Every finding carries its row id. The rules read the same tables the export and the
//! game use (the mod-database loader's chunk list, the spell jobs of `AddSpell`'s switch, the
//! monument kinds the map loader accepts).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use sf_data::Database;
use sf_lua::lex::Token;

use super::folder::{original_map_path, MapIndex};
use super::walk::{self, extension, ModFile};
use super::{export::entry_scripts, gamedata, stub, Level, Note};
use crate::loader;
use crate::manifest::ModManifest;
use crate::textoverlay::{FieldValue, OverlayRow, TextOverlay};

const SPELLS: u16 = 2002;
const RACES: u16 = 2022;
const UNITS: u16 = 2024;
/// OpenForce's race-extension table, and the first id it used (read only; `DATA-01-15`).
const RACE_EXTENSION: u16 = sf_game::rts::catalog::RACE_EXTENSION;
const RACE_EXTENSION_LEGACY: u16 = sf_game::rts::catalog::RACE_EXTENSION_LEGACY;
const BUILDINGS: u16 = 2029;
const OBJECTS: u16 = 2050;
const SPELL_LINES: u16 = 2054;
/// The hero monument's object kind: the AI and respawn single it out (F3).
const HERO_MONUMENT: i64 = 0x309;
/// OpenForce's own monument kinds for an eighth and later race (M4).
const MOD_MONUMENTS: std::ops::RangeInclusive<u16> = 0x400..=0x4FF;
/// The largest map the check opens.
const MAX_MAP_BYTES: u64 = 64 * 1024 * 1024;
/// The most findings of one row from one file.
const MAX_PER_FILE: usize = 8;

/// What the check reads besides the mod folder.
#[derive(Clone, Copy, Default)]
pub struct Context<'a> {
    /// The player's own database; without it the rules that compare ids say they did not run.
    pub base: Option<&'a Database>,
    /// The original maps' names (M2).
    pub maps: Option<&'a MapIndex>,
}

/// Run every rule over the mod folder.
pub fn check(mod_dir: &Path, cx: &Context<'_>) -> Result<Vec<Note>, String> {
    let manifest = ModManifest::load(mod_dir)?;
    let files = walk::files(mod_dir)?;
    let mut notes = Vec::new();
    let entry = manifest.as_ref().map(entry_scripts).unwrap_or_default();

    if let Some(manifest) = &manifest {
        manifest_rules(manifest, &mut notes);
    }
    let overlays = match gamedata::overlays(&files) {
        Ok(overlays) => overlays,
        Err(e) => {
            notes.push(Note::new(Level::Error, "D1", "data", e));
            Vec::new()
        }
    };
    let added = Added::of(&overlays, cx.base);
    data_rules(&overlays, &added, cx, &mut notes);
    for file in &files {
        file_rules(file, &entry, &mut notes);
        let lower = file.rel.to_ascii_lowercase();
        if extension(&lower) == "map" {
            map_rules(file, cx, &added, &mut notes);
        }
        if extension(&lower) == "cff" {
            cff_rules(file, cx, &mut notes);
        }
    }
    let (_, building_notes) =
        stub::buildings_of(&files, manifest.as_ref().map_or("", |m| m.id.as_str()));
    notes.extend(building_notes.into_iter().filter(|n| n.row == "B2"));
    notes.sort_by_key(|n| n.level);
    Ok(notes)
}

/// The largest `.cff` the check opens (a mod's delta database is small; the D1 export is the
/// owner's 101 MB database, which is still read whole to classify it).
const MAX_CFF_BYTES: u64 = 256 * 1024 * 1024;

/// **D2 (DOC-02): a delta `.cff` drops every chunk the original's mod-database loader does not
/// open.** The loader is one train of 25 calls and 27 chunk opens (`0x0064C230`, the table in
/// [`crate::loader::MOD_DB_LOADER_STEPS`]), each with one fixed version; a chunk outside it, or a
/// chunk at another version, is never read from a mod database and the edit silently does nothing.
/// The rule lists them by id and name, and says when the file is a whole database instead (which
/// the original does read as its own `data\GameData.cff`).
fn cff_rules(file: &ModFile, cx: &Context<'_>, notes: &mut Vec<Note>) {
    let meta = match std::fs::metadata(&file.path) {
        Ok(meta) => meta,
        Err(e) => {
            notes.push(Note::new(
                Level::Warning,
                "D2",
                &file.rel,
                format!("the file cannot be read: {e}"),
            ));
            return;
        }
    };
    if meta.len() > MAX_CFF_BYTES {
        notes.push(Note::new(
            Level::Info,
            "D2",
            &file.rel,
            format!(
                "{} bytes: larger than the {MAX_CFF_BYTES}-byte check bound, not read",
                meta.len()
            ),
        ));
        return;
    }
    let bytes = match std::fs::read(&file.path) {
        Ok(bytes) => bytes,
        Err(e) => {
            notes.push(Note::new(
                Level::Warning,
                "D2",
                &file.rel,
                format!("the file cannot be read: {e}"),
            ));
            return;
        }
    };
    let container = match sf_io::chunkfile::ChunkFile::parse(&bytes) {
        Ok(container) => container,
        Err(e) => {
            notes.push(Note::new(
                Level::Error,
                "D2",
                &file.rel,
                format!("not a chunk container: {e}"),
            ));
            return;
        }
    };
    let ids: BTreeSet<u16> = container.chunks().iter().map(|c| c.base_id()).collect();
    // A whole database (every chunk of the player's has a descriptor) is the D1 replacement, not
    // a delta: the original reads it as its own data\GameData.cff and drops nothing.
    if let Some(base) = cx.base {
        let base_ids: BTreeSet<u16> = base.tables.iter().map(|t| t.id).collect();
        if !base_ids.is_empty() && base_ids.is_subset(&ids) {
            notes.push(Note::new(
                Level::Info,
                "D1",
                &file.rel,
                format!(
                    "a whole database ({} chunks, every one of the player's): the original reads \
                     it as its data\\GameData.cff, not through the mod loader",
                    ids.len()
                ),
            ));
            return;
        }
    }
    let mut dropped: Vec<String> = Vec::new();
    let mut wrong_version: Vec<String> = Vec::new();
    for descriptor in container.chunks() {
        let id = descriptor.base_id();
        let name = sf_data::fields::spec(id).map_or("unknown", |s| s.name);
        let entry = format!("{id} ({name})");
        if !loader::opens_id(id) {
            dropped.push(entry);
        } else if !loader::opens(id, descriptor.version) {
            wrong_version.push(format!("{entry} version {}", descriptor.version));
        }
    }
    for entry in dropped.iter().take(MAX_PER_FILE) {
        notes.push(Note::new(
            Level::Warning,
            "D2",
            &file.rel,
            format!(
                "chunk {entry}: the original's mod-database loader never opens it, so a delta \
                 .cff loses this edit (only a whole data\\GameData.cff carries it)"
            ),
        ));
    }
    if dropped.len() > MAX_PER_FILE {
        notes.push(Note::new(
            Level::Warning,
            "D2",
            &file.rel,
            format!(
                "and {} more chunk(s) the mod loader never opens",
                dropped.len() - MAX_PER_FILE
            ),
        ));
    }
    for entry in wrong_version.iter().take(MAX_PER_FILE) {
        notes.push(Note::new(
            Level::Warning,
            "D2",
            &file.rel,
            format!(
                "chunk {entry}: the original opens this chunk at another version, so the delta's \
                 rows are not read (the versions are in `sf_mod::loader::MOD_DB_LOADER_STEPS`)"
            ),
        ));
    }
}

fn manifest_rules(manifest: &ModManifest, notes: &mut Vec<Note>) {
    let subject = crate::manifest::MANIFEST_NAME;
    if !manifest.scripts.is_empty() || !manifest.addons.is_empty() {
        notes.push(Note::new(
            Level::Warning,
            "P4",
            subject,
            format!(
                "{} entry script(s) in \"scripts\"/\"addons\" run only in OpenForce",
                manifest.scripts.len() + manifest.addons.len()
            ),
        ));
    }
    if !manifest.options.is_empty() {
        notes.push(Note::new(
            Level::Warning,
            "P4",
            subject,
            format!(
                "the {} mod option(s) run only in OpenForce",
                manifest.options.len()
            ),
        ));
    }
}

fn file_rules(file: &ModFile, entry: &BTreeSet<String>, notes: &mut Vec<Note>) {
    let lower = file.rel.to_ascii_lowercase();
    let ext = extension(&lower);
    let top = lower.split('/').next().unwrap_or_default();
    if lower == "tuning.conf" || lower.starts_with("ui/layout/") {
        notes.push(Note::new(
            Level::Warning,
            "P5",
            &file.rel,
            "only OpenForce reads it",
        ));
    }
    let hd = matches!(top, "textures_hd" | "models_hd" | "faces" | "audio");
    if !hd && ext == "ktx2" && !lower.ends_with(".r.ktx2") && !lower.ends_with(".rg.ktx2") {
        notes.push(Note::new(
            Level::Warning,
            "A1",
            &file.rel,
            "the original cannot read KTX2; the folder export writes a DDS",
        ));
    }
    if !hd && matches!(ext.as_str(), "aac" | "ogg" | "opus" | "flac") {
        notes.push(Note::new(
            Level::Warning,
            "A3",
            &file.rel,
            "the original names only .wav and .mp3; the folder export writes a WAV",
        ));
    }
    if ext == "lua" && !entry.contains(&lower) {
        if let Ok(source) = walk::read(file) {
            script_rules(&file.rel, &source, notes);
        }
    }
}

/// S3 and S4 for a script the original would load.
pub fn script_rules(rel: &str, source: &[u8], notes: &mut Vec<Note>) {
    if sf_lua::wants_lua55(source) {
        notes.push(Note::new(
            Level::Error,
            "S3",
            rel,
            "a --!lua55 script is a syntax error in the original (Lua 4.0)",
        ));
        return;
    }
    // Tokens, not text: a comment or a string that names SFSF is not a use.
    let Ok(tokens) = sf_lua::lex(source) else {
        return;
    };
    for global in ["SFSF", "Events"] {
        let is_name = |t: &Token| matches!(t, Token::Name(n) if n == global);
        let used = tokens
            .windows(2)
            .any(|w| matches!(w, [a, b] if is_name(&a.token) && matches!(b.token, Token::Dot)));
        if !used {
            continue;
        }
        let guarded = tokens
            .windows(3)
            .any(|w| matches!(w, [a, b, c] if matches!(a.token, Token::If) && is_name(&b.token) && matches!(c.token, Token::Then)));
        let (level, message) = if guarded {
            (
                Level::Info,
                format!(
                    "uses {global} behind an \"if {global} then\" guard; check that every use is \
                     inside it"
                ),
            )
        } else {
            (
                Level::Error,
                format!(
                    "uses {global}, which is nil in the original: the rest of this script load \
                     fails. Guard it with \"if {global} then ... end\""
                ),
            )
        };
        notes.push(Note::new(level, "S4", rel, message));
    }
}

/// The keys the mod's overlays add: those the base database does not have.
#[derive(Default)]
struct Added {
    units: BTreeSet<i64>,
    buildings: BTreeSet<i64>,
    objects: BTreeSet<i64>,
    races: BTreeSet<i64>,
}

fn base_keys(base: &Database, chunk: u16) -> BTreeSet<i64> {
    let Some(table) = base.table(chunk) else {
        return BTreeSet::new();
    };
    let Some(field) = crate::identity_field(chunk) else {
        return BTreeSet::new();
    };
    table
        .iter()
        .filter_map(|r| r.value(field).and_then(|v| v.as_i64()))
        .collect()
}

/// The keys an overlay gives rows to.
fn written_keys(overlay: &TextOverlay) -> impl Iterator<Item = i64> + '_ {
    overlay
        .rows
        .iter()
        .chain(overlay.append_rows.iter())
        .map(|r| r.key)
        .chain(
            overlay
                .row_sets
                .iter()
                .filter(|s| !s.rows.is_empty())
                .map(|s| s.key),
        )
        .chain(
            overlay
                .outline_sets
                .iter()
                .filter(|s| !s.rows.is_empty())
                .map(|s| s.key),
        )
        .filter_map(|k| i64::try_from(k).ok())
}

fn rows_of(overlay: &TextOverlay) -> impl Iterator<Item = &OverlayRow> {
    overlay
        .rows
        .iter()
        .chain(overlay.row_sets.iter().flat_map(|s| s.rows.iter()))
        .chain(overlay.append_rows.iter())
}

fn int_field(row: &OverlayRow, name: &str) -> Option<i64> {
    row.fields
        .iter()
        .find(|f| f.field == name)
        .and_then(|f| match f.value {
            FieldValue::Int(n) => Some(n),
            _ => None,
        })
}

impl Added {
    fn of(overlays: &[TextOverlay], base: Option<&Database>) -> Added {
        let mut added = Added::default();
        let Some(base) = base else {
            return added;
        };
        for overlay in overlays {
            let set = match overlay.chunk {
                UNITS => &mut added.units,
                BUILDINGS => &mut added.buildings,
                OBJECTS => &mut added.objects,
                RACES => &mut added.races,
                _ => continue,
            };
            let known = base_keys(base, overlay.chunk);
            set.extend(written_keys(overlay).filter(|k| !known.contains(k)));
        }
        added
    }
}

fn data_rules(overlays: &[TextOverlay], added: &Added, cx: &Context<'_>, notes: &mut Vec<Note>) {
    if overlays.is_empty() {
        return;
    }
    notes.push(Note::new(
        Level::Warning,
        "D1",
        "data",
        format!(
            "the original reads no data/*.json ({} file(s)): without the GameData.cff export \
             none of the data edits change anything",
            overlays.len()
        ),
    ));
    for overlay in overlays {
        let chunk = overlay.chunk;
        if loader::opens_id(chunk) {
            continue;
        }
        let name = sf_data::fields::spec(chunk).map_or("unknown", |s| s.name);
        let why = if chunk == RACE_EXTENSION {
            "is OpenForce's own: no loader of the original reads it".to_string()
        } else if chunk == RACE_EXTENSION_LEGACY {
            "is OpenForce's first race-table id; the original reads 2027 as 5-byte unit-action \
             rows (DATA-01-15), so the table moved to 2037 and a delta database of 2027 rows would \
             feed the original actions it cannot place"
                .to_string()
        } else {
            "is never read from a mod database by the original: only a full GameData.cff carries \
             it"
            .to_string()
        };
        notes.push(Note::new(
            Level::Warning,
            "D2",
            format!("data/{chunk}.json"),
            format!("chunk {chunk} ({name}) {why}"),
        ));
    }
    let Some(base) = cx.base else {
        notes.push(Note::new(
            Level::Info,
            "",
            "data",
            "no game database is loaded: the new-spell-line and new-race rules did not run",
        ));
        return;
    };
    spell_line_rules(overlays, base, notes);
    race_rules(overlays, added, base, notes);
}

/// L1: a line the mod brings in has no job in `AddSpell`'s switch.
fn spell_line_rules(overlays: &[TextOverlay], base: &Database, notes: &mut Vec<Note>) {
    let mut vanilla = base_keys(base, SPELL_LINES);
    if let Some(table) = base.table(SPELLS) {
        vanilla.extend(
            table
                .iter()
                .filter_map(|r| r.u16("SpellLine"))
                .map(i64::from),
        );
    }
    let mut new_lines: BTreeMap<i64, &'static str> = BTreeMap::new();
    for overlay in overlays {
        match overlay.chunk {
            SPELLS => {
                for line in rows_of(overlay).filter_map(|r| int_field(r, "SpellLine")) {
                    if !vanilla.contains(&line) {
                        new_lines.insert(line, "data/2002.json");
                    }
                }
            }
            SPELL_LINES => {
                for line in written_keys(overlay).filter(|k| !vanilla.contains(k)) {
                    new_lines.entry(line).or_insert("data/2054.json");
                }
            }
            _ => {}
        }
    }
    for (line, subject) in new_lines {
        let job = u16::try_from(line).map_or(0, sf_game::spells::spell_job);
        if job == 0 {
            notes.push(Note::new(
                Level::Error,
                "L1",
                subject,
                format!(
                    "line {line} has no job in the original: its spells are stored and never \
                     processed (SFSF can give it one: the stub export)"
                ),
            ));
        }
    }
}

/// F1, F3 and M4 for the races the mod adds.
fn race_rules(overlays: &[TextOverlay], added: &Added, base: &Database, notes: &mut Vec<Note>) {
    let shipped = base_keys(base, RACES);
    let mut new_races: BTreeSet<i64> = added.races.clone();
    for overlay in overlays
        .iter()
        .filter(|o| o.chunk == RACE_EXTENSION || o.chunk == RACE_EXTENSION_LEGACY)
    {
        let subject = format!("data/{}.json", overlay.chunk);
        new_races.extend(written_keys(overlay).filter(|k| !shipped.contains(k)));
        for row in rows_of(overlay) {
            let Some(monument) = int_field(row, "MonumentObject") else {
                continue;
            };
            let race = i64::try_from(row.key).unwrap_or_default();
            if shipped.contains(&race) {
                continue;
            }
            if monument == HERO_MONUMENT {
                notes.push(Note::new(
                    Level::Error,
                    "F3",
                    subject.clone(),
                    format!(
                        "race {race} takes monument 0x309, which in the original is the hero \
                         monument (AI and respawn treat it specially)"
                    ),
                ));
            } else if u16::try_from(monument).is_ok_and(|m| MOD_MONUMENTS.contains(&m)) {
                notes.push(Note::new(
                    Level::Error,
                    "M4",
                    subject.clone(),
                    format!(
                        "race {race} takes monument 0x{monument:X}; the original's map loader \
                         accepts only 0x301 and 0x303..0x309"
                    ),
                ));
            }
        }
    }
    for race in new_races {
        notes.push(Note::new(
            Level::Error,
            "F1",
            "data",
            format!(
                "new race {race} is not playable in the original: the headquarters, the \
                 monument's race and the rune races are in the exe"
            ),
        ));
    }
}

/// M2, M3 and M4 for one map.
fn map_rules(file: &ModFile, cx: &Context<'_>, added: &Added, notes: &mut Vec<Note>) {
    let lower = file.rel.to_ascii_lowercase();
    let top = lower.split('/').next().unwrap_or_default();
    if top == "maps" || !lower.contains('/') {
        let empty = MapIndex::default();
        match original_map_path(&file.rel, cx.maps.unwrap_or(&empty)) {
            Ok(dest) => notes.push(Note::new(
                Level::Warning,
                "M2",
                &file.rel,
                format!("the original opens {dest}: the folder export writes it there"),
            )),
            Err(why) => notes.push(Note::new(Level::Error, "M2", &file.rel, why)),
        }
    }
    let size = std::fs::metadata(&file.path).map(|m| m.len()).unwrap_or(0);
    if size > MAX_MAP_BYTES {
        return;
    }
    let Ok(doc) = walk::read(file).and_then(|b| {
        sf_map::MapDocument::parse(&b).map_err(|e| format!("does not parse as a map: {e}"))
    }) else {
        // The package check reports a map that does not parse.
        return;
    };
    let mut found: Vec<Note> = Vec::new();
    let mut only_here = |kind: &str, id: u16, set: &BTreeSet<i64>, cell: (u16, u16)| {
        if set.contains(&i64::from(id)) {
            found.push(Note::new(
                Level::Error,
                "M3",
                &file.rel,
                format!(
                    "({}, {}) places {kind} {id}, which only the mod's data has: it needs the \
                     GameData.cff export",
                    cell.0, cell.1
                ),
            ));
        }
    };
    for b in &doc.views.creos {
        only_here("building", b.building_id(), &added.buildings, b.cell());
    }
    for u in &doc.views.objects {
        only_here("unit", u.unit_id(), &added.units, (u.w0, u.w1));
    }
    for o in &doc.views.world_objects {
        only_here(
            "object",
            o.object_type,
            &added.objects,
            (o.id_low, o.id_high),
        );
    }
    for special in &doc.views.specials {
        let kind = special.object_id();
        if MOD_MONUMENTS.contains(&kind) {
            found.push(Note::new(
                Level::Error,
                "M4",
                &file.rel,
                format!(
                    "({}, {}) places monument 0x{kind:X}; the original's loader accepts only \
                     0x301 and 0x303..0x309",
                    special.id_low, special.id_high
                ),
            ));
        }
    }
    cap(found, notes);
}

/// At most [`MAX_PER_FILE`] findings of each row, then a count of the rest.
fn cap(found: Vec<Note>, notes: &mut Vec<Note>) {
    let mut seen: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut rest: BTreeMap<&'static str, (Note, usize)> = BTreeMap::new();
    for note in found {
        let count = seen.entry(note.row).or_default();
        *count += 1;
        if *count <= MAX_PER_FILE {
            notes.push(note);
        } else {
            rest.entry(note.row).or_insert((note, 0)).1 += 1;
        }
    }
    for (_, (mut note, count)) in rest {
        note.message = format!("{count} more placement(s) like this are not listed");
        notes.push(note);
    }
}
