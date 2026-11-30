// SPDX-License-Identifier: GPL-3.0-or-later
//! Every scripted gate and object change of the three campaigns, applied on its real map
//! (gatefix-final, P7c): for each `OnPortalEvent` gate, `ChangeObject`, `PlaceObject` and
//! `RemoveObject` call of the shipped Lua with literal arguments, the call is applied on the map's
//! world (footprints set) and the outcome is read off the grid: was it taken, did cells open, did
//! two sectors join (a route across the opening that did not exist before).
//!
//! The defect it guards against: `ChangeObject` to a type outside the engine's table was refused
//! without a trace (OBJECT-01-14), so a gate "opened" in the object table's absence of change and
//! the ground behind it stayed walled off.
//!
//! Heavy (loads every campaign map): `cargo test -p sf-scriptapi --test object_sweep -- --ignored
//! --nocapture`. Needs the install, the corpus and the Lua sources next to it
//! (`<corpus>/../lua_sources/script`, or `SPELLFORCE_LUA`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sf_game::footprint::FootprintCatalog;
use sf_game::{Cell, JobTable, MapGrid, World};

#[derive(Clone, Debug)]
enum Call {
    /// `OnPortalEvent` in the script of the object `script`: closed and open types.
    Gate {
        script: u32,
        x: i64,
        y: i64,
        open: u16,
        closed: u16,
        type_name: String,
    },
    Change {
        x: i64,
        y: i64,
        object: u16,
    },
    Place {
        x: i64,
        y: i64,
        object: u16,
    },
    Remove {
        x: i64,
        y: i64,
        object: u16,
    },
}

#[derive(Clone, Debug)]
struct Site {
    platform: u32,
    file: String,
    line: usize,
    call: Call,
}

fn lua_root() -> Option<PathBuf> {
    let root = std::env::var_os("SPELLFORCE_LUA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            common::corpus_root().map(|c| c.parent().unwrap_or(Path::new(".")).join("lua_sources"))
        })?;
    root.join("script").is_dir().then_some(root)
}

/// `Name = { Open = 2608, Closed = 2607, ...` lines of `GdsGlobalEventSystem.lua`.
fn gate_types(lua: &Path) -> BTreeMap<String, (u16, u16)> {
    let text = std::fs::read(lua.join("script").join("GdsGlobalEventSystem.lua")).unwrap();
    let text = String::from_utf8_lossy(&text);
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let Some((name, rest)) = line.split_once('=') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric()) {
            continue;
        }
        let (Some(open), Some(closed)) = (field(rest, "Open"), field(rest, "Closed")) else {
            continue;
        };
        out.insert(name.to_string(), (open as u16, closed as u16));
    }
    out
}

/// `key = <integer>` in `body`, the key on a word boundary.
fn field(body: &str, key: &str) -> Option<i64> {
    let bytes = body.as_bytes();
    let mut from = 0;
    while let Some(pos) = body[from..].find(key) {
        let at = from + pos;
        from = at + key.len();
        let before_ok =
            at == 0 || !(bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_');
        let rest = body[from..].trim_start();
        if !before_ok || !rest.starts_with('=') {
            continue;
        }
        let rest = rest[1..].trim_start();
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if !digits.is_empty() {
            // A literal only: `Object = 803 + n` is not.
            let after = rest[digits.len()..].trim_start();
            if after.is_empty() || after.starts_with(',') || after.starts_with('}') {
                return digits.parse().ok();
            }
        }
    }
    None
}

fn word_after(body: &str, key: &str) -> Option<String> {
    let at = body.find(key)?;
    let rest = body[at + key.len()..]
        .trim_start()
        .strip_prefix('=')?
        .trim_start();
    let word: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    (!word.is_empty()).then_some(word)
}

fn scan(lua: &Path, types: &BTreeMap<String, (u16, u16)>) -> Vec<Site> {
    let mut sites = Vec::new();
    let mut folders: Vec<_> = std::fs::read_dir(lua.join("script"))
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .collect();
    folders.sort_by_key(|e| e.file_name());
    for folder in folders {
        let name = folder.file_name().to_string_lossy().to_string();
        let Ok(platform) = name.trim_start_matches(['p', 'P']).parse::<u32>() else {
            continue;
        };
        let mut files: Vec<_> = std::fs::read_dir(folder.path())
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lua")))
            .collect();
        files.sort();
        for file in files {
            let raw = std::fs::read(&file).unwrap();
            let text = String::from_utf8_lossy(&raw).to_string();
            let stem = file.file_stem().unwrap().to_string_lossy().to_string();
            let script: u32 = stem
                .trim_start_matches('n')
                .chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .unwrap_or(0);
            // One string without the `--` comments, with the line of each offset kept.
            let mut clean = String::new();
            let mut starts = Vec::new();
            for (n, line) in text.lines().enumerate() {
                starts.push((clean.len(), n + 1));
                clean.push_str(line.split("--").next().unwrap_or(""));
                clean.push('\n');
            }
            let line_of = |at: usize| {
                starts
                    .iter()
                    .rev()
                    .find(|(s, _)| *s <= at)
                    .map_or(0, |(_, n)| *n)
            };
            for (keyword, which) in [
                ("OnPortalEvent", 0),
                ("ChangeObject", 1),
                ("PlaceObject", 2),
                ("RemoveObject", 3),
            ] {
                let mut from = 0;
                while let Some(pos) = clean[from..].find(keyword) {
                    let at = from + pos;
                    from = at + keyword.len();
                    let rest = &clean[from..];
                    let Some(open) = rest.find('{') else {
                        continue;
                    };
                    if !rest[..open].trim().is_empty() {
                        continue;
                    }
                    // The body to the brace that matches the first one.
                    let mut depth = 0;
                    let mut end = rest.len();
                    for (i, c) in rest.char_indices().skip(open) {
                        match c {
                            '{' => depth += 1,
                            '}' => {
                                depth -= 1;
                                if depth == 0 {
                                    end = i;
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                    let body = &rest[open + 1..end];
                    let call = match which {
                        0 => {
                            let Some(type_name) = word_after(body, "Type") else {
                                continue;
                            };
                            let Some(&(open, closed)) = types.get(&type_name) else {
                                continue;
                            };
                            Call::Gate {
                                script,
                                x: field(body, "X").unwrap_or(-1),
                                y: field(body, "Y").unwrap_or(-1),
                                open,
                                closed,
                                type_name,
                            }
                        }
                        _ => {
                            let (Some(x), Some(y), Some(object)) =
                                (field(body, "X"), field(body, "Y"), field(body, "Object"))
                            else {
                                continue;
                            };
                            let object = object as u16;
                            match which {
                                1 => Call::Change { x, y, object },
                                2 => Call::Place { x, y, object },
                                _ => Call::Remove { x, y, object },
                            }
                        }
                    };
                    sites.push(Site {
                        platform,
                        file: file.file_name().unwrap().to_string_lossy().to_string(),
                        line: line_of(at),
                        call,
                    });
                }
            }
        }
    }
    sites
}

/// The passable cells of the window with their sectors.
fn window(world: &World, at: Cell, radius: i32) -> Vec<(Cell, u32)> {
    let mut out = Vec::new();
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let (Ok(x), Ok(y)) = (
                u16::try_from(i32::from(at.x) + dx),
                u16::try_from(i32::from(at.y) + dy),
            ) else {
                continue;
            };
            let c = Cell::new(x, y);
            if world.grid.passable(c) {
                out.push((c, u32::from(world.grid.sector(c))));
            }
        }
    }
    out
}

/// Two cells that were different sectors in `a` and are one in `b` (both passable in both).
fn joins(a: &[(Cell, u32)], b: &[(Cell, u32)]) -> bool {
    let before: BTreeMap<Cell, u32> = a.iter().copied().collect();
    let mut after_groups: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for (cell, sector) in b {
        if let Some(&was) = before.get(cell) {
            if was != 0 && *sector != 0 {
                after_groups.entry(*sector).or_default().insert(was);
            }
        }
    }
    after_groups.values().any(|set| set.len() > 1)
}

#[derive(Debug, Default)]
struct Row {
    refused: Vec<String>,
    joined: Vec<String>,
    cells_only: Vec<String>,
    inert: Vec<String>,
    split: Vec<String>,
    gates: usize,
    gates_ok: usize,
    /// Gate scripts no map object carries (the script exists, the map never places the gate).
    unplaced: Vec<String>,
    /// Calls on a cell with no object or another type: a script's own miss or the second copy of
    /// a removal; the engine's handler refuses them as well (0x00757240 tests the standing type).
    parity: Vec<String>,
}

fn map_path(tables: &sf_game::CampaignTables, platform: u32) -> Option<PathBuf> {
    let file = tables.map_file(platform)?;
    let rel = format!("map/{}.map", file.replace('\\', "/"));
    // The corpus folders are lower case for the base campaign (`campaign`), `Campaign2` etc.
    let root = common::corpus_root()?;
    let direct = root.join(&rel);
    if direct.is_file() {
        return Some(direct);
    }
    let parts: Vec<&str> = rel.split('/').collect();
    let mut path = root;
    for part in parts {
        let found = std::fs::read_dir(&path)
            .ok()?
            .filter_map(Result::ok)
            .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(part))?;
        path = found.path();
    }
    path.is_file().then_some(path)
}

#[test]
#[ignore = "heavy: loads every campaign map, a few minutes"]
fn every_scripted_gate_and_object_change_opens_a_route_on_its_map() {
    let (Some(install), Some(lua)) = (common::install_root(), lua_root()) else {
        eprintln!("skipped: install, corpus or Lua sources absent");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let footprints = Arc::new(FootprintCatalog::from_database(&db));
    let tables = sf_game::CampaignTables::from_database(&db);
    let types = gate_types(&lua);
    assert!(types.len() >= 13, "gate types read: {types:?}");
    let sites = scan(&lua, &types);
    eprintln!("{} call sites with literal arguments", sites.len());
    let mut by_platform: BTreeMap<u32, Vec<Site>> = BTreeMap::new();
    for s in sites {
        by_platform.entry(s.platform).or_default().push(s);
    }
    let mut table: Vec<(u32, String, Row)> = Vec::new();
    let mut failures: Vec<String> = Vec::new();
    for (platform, sites) in &by_platform {
        let Some(path) = map_path(&tables, *platform) else {
            continue;
        };
        let Ok(doc) = sf_map::MapDocument::load(&path) else {
            continue;
        };
        let Ok(grid) = MapGrid::from_map_with(&doc, Some(&footprints)) else {
            continue;
        };
        let mut world = World::new(grid, JobTable::from_millis(&[]));
        world.platform = *platform;
        world.footprints = Some(footprints.clone());
        world.place_campaign_objects(&doc);
        let mut row = Row::default();
        for site in sites {
            let tag = format!("{}:{}", site.file, site.line);
            match &site.call {
                Call::Gate {
                    script,
                    x,
                    y,
                    open,
                    closed,
                    type_name,
                } => {
                    row.gates += 1;
                    // The gate is the object that carries the script; its own cell, not the
                    // literal (the engine's `X, Y` of the portal event is the machine's position).
                    let Some(cell) = world
                        .map_objects
                        .iter()
                        .find(|o| o.script_id == *script)
                        .map(|o| o.cell)
                    else {
                        row.gates -= 1;
                        row.unplaced.push(format!("{tag} {type_name} ({x},{y})"));
                        continue;
                    };
                    let kind_now = world.map_objects.at(cell).map(|o| o.kind);
                    // The script closes the gate first (`OneTimeInitAction`), then opens it.
                    if kind_now != Some(*closed) && !world.change_map_object(cell, *closed, None) {
                        failures.push(format!(
                            "{platform} {tag} {type_name}: cannot close at {cell:?} (object {kind_now:?})"
                        ));
                        continue;
                    }
                    let before = window(&world, cell, 10);
                    if !world.change_map_object(cell, *open, None) {
                        row.refused
                            .push(format!("{tag} {type_name} {closed}->{open}"));
                        failures.push(format!(
                            "{platform} {tag} {type_name}: ChangeObject {closed}->{open} refused at {cell:?}"
                        ));
                        continue;
                    }
                    row.gates_ok += 1;
                    let after = window(&world, cell, 10);
                    let note = format!("{tag} {type_name} {cell:?}");
                    if joins(&before, &after) {
                        row.joined.push(note);
                    } else if after.len() > before.len() {
                        row.cells_only.push(note);
                    } else {
                        row.inert.push(note);
                    }
                }
                Call::Change { x, y, object } => {
                    let cell = Cell::new(*x as u16, *y as u16);
                    let before = window(&world, cell, 10);
                    let had = world.map_objects.at(cell).map(|o| o.kind);
                    if !world.change_map_object(cell, *object, None) {
                        let note = format!("{tag} Change {had:?}->{object} at {cell:?}");
                        let engine_takes = had.is_some_and(sf_game::objects::is_misc)
                            && sf_game::objects::is_misc(*object)
                            && !had.is_some_and(sf_game::objects::is_special);
                        if engine_takes {
                            failures.push(format!(
                                "{platform} {note}: refused although the engine takes it"
                            ));
                            row.refused.push(note);
                        } else {
                            row.parity.push(note);
                        }
                        continue;
                    }
                    let after = window(&world, cell, 10);
                    let note = format!("{tag} Change {had:?}->{object} {cell:?}");
                    if joins(&before, &after) {
                        row.joined.push(note);
                    } else if after.len() > before.len() {
                        row.cells_only.push(note);
                    } else if joins(&after, &before) {
                        row.split.push(note);
                    } else {
                        row.inert.push(note);
                    }
                }
                Call::Place { x, y, object } => {
                    let cell = Cell::new(*x as u16, *y as u16);
                    let before = window(&world, cell, 10);
                    let occupied = world.map_objects.at(cell).map(|o| o.kind);
                    if !world.set_map_object(cell, *object, 0, false, false) {
                        let note =
                            format!("{tag} Place {object} at {cell:?} (standing: {occupied:?})");
                        if occupied.is_none() && sf_game::objects::is_misc(*object) {
                            failures.push(format!("{platform} {note}: refused on a free cell"));
                            row.refused.push(note);
                        } else {
                            row.parity.push(note);
                        }
                        continue;
                    }
                    let after = window(&world, cell, 10);
                    let note = format!("{tag} Place {object} {cell:?}");
                    if joins(&after, &before) {
                        row.split.push(note);
                    } else {
                        row.inert.push(note);
                    }
                }
                Call::Remove { x, y, object } => {
                    let cell = Cell::new(*x as u16, *y as u16);
                    let before = window(&world, cell, 10);
                    let had = world.map_objects.at(cell).map(|o| o.kind);
                    if !world.set_map_object(cell, *object, 0, true, false) {
                        let note = format!("{tag} Remove {object} at {cell:?} (standing: {had:?})");
                        if had == Some(*object) && !sf_game::objects::is_special(*object) {
                            failures.push(format!(
                                "{platform} {note}: refused although the type matches"
                            ));
                            row.refused.push(note);
                        } else {
                            row.parity.push(note);
                        }
                        continue;
                    }
                    let after = window(&world, cell, 10);
                    let note = format!("{tag} Remove {object} {cell:?}");
                    if joins(&before, &after) {
                        row.joined.push(note);
                    } else if after.len() > before.len() {
                        row.cells_only.push(note);
                    } else {
                        row.inert.push(note);
                    }
                }
            }
        }
        table.push((
            *platform,
            path.file_name().unwrap().to_string_lossy().to_string(),
            row,
        ));
    }
    eprintln!("platform | map | gates ok/all | gates unplaced | joined | cells freed only | inert | split | parity-refused | REFUSED");
    for (platform, map, row) in &table {
        eprintln!(
            "{platform} | {map} | {}/{} | {} | {} | {} | {} | {} | {} | {}",
            row.gates_ok,
            row.gates,
            row.unplaced.len(),
            row.joined.len(),
            row.cells_only.len(),
            row.inert.len(),
            row.split.len(),
            row.parity.len(),
            row.refused.len()
        );
        for r in &row.refused {
            eprintln!("    REFUSED {r}");
        }
        for r in &row.unplaced {
            eprintln!("    UNPLACED-GATE {r}");
        }
        for r in row
            .inert
            .iter()
            .filter(|r| r.contains("Tor") || r.contains("Gate"))
        {
            eprintln!("    INERT-GATE {r}");
        }
    }
    assert!(
        failures.is_empty(),
        "gate failures:\n{}",
        failures.join("\n")
    );
}
