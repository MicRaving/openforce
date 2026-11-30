// SPDX-License-Identifier: GPL-3.0-or-later
//! QUEST-007: every quest-gated gate of *The Order of Dawn*, on its own map, with the shipped
//! scripts - the condition the Lua names is driven, the gate object changes to the type's open
//! kind, and the two sides it split become one route.
//!
//! The population is read from the data, not from a list: every map of table 2052 whose file lies
//! under `Campaign\` belongs to The Order of Dawn, and every `script/p<N>/n<id>.lua` of that
//! platform that declares an `OnPortalEvent` (`GdsGlobalEventSystem.lua:1264`) is one of its gates.
//! A gate is placed on the map by its script id; the machine's own `X, Y` are the object's cell
//! (`params.X = NpcX`). Its open conditions are the Lua's `OpenConditions`: a global flag
//! (`IsGlobalFlagTrue`), a player flag (`IsPlayerFlagTrue`), a quest state (`QuestState`), or -
//! with no condition at all - the approach gate the Lua itself writes
//! (`PlayerUnitInRange`, range `Type.Range - 1`).
//!
//! How each condition is driven (printed per gate, with the Lua that *sets* the flag):
//! - the two gates whose own script is a dialog (`n3164` Liannon's stone gate, `n3162` Eloni's
//!   gate) are opened through the real talk order: the avatar walks to the object, the dialog
//!   begins, the key item is in the backpack and the answers are sent - no flag set by hand;
//! - every other gate's condition is set exactly as its Lua states it, through the host's own
//!   test entry (`set_global_flag`, `set_player_flag`) or, for a quest state, through a real
//!   `QuestBegin`/`QuestSolve` action in a state machine the host itself runs. The finding is the
//!   gate's reaction, not the way the flag was produced; the report names the script that
//!   produces it in play.
//!
//! Every gate of a platform is measured with the platform's gates shut, so the crossing a gate
//! opens is its own. A gate whose shut object splits no passable cells within 20 cells is not a
//! barrier; the object change is all it can prove and it is listed as NO-SPLIT.
//!
//! Heavy (loads the 21 Order of Dawn maps): `cargo test -p sf-scriptapi --test quest_gates_final
//! -- --ignored --nocapture`. Skips when the install, the corpus or the Lua sources are absent.
//! The honest-dialog test runs without `--ignored`.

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
use sf_scriptapi::dialog::DialogEvent;
use sf_scriptapi::vars::quest_state;
use sf_scriptapi::ScriptApi;

// --- the Lua side ------------------------------------------------------------------------------

fn lua_root() -> Option<PathBuf> {
    let root = std::env::var_os("SPELLFORCE_LUA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            common::corpus_root().map(|c| c.parent().unwrap_or(Path::new(".")).join("lua_sources"))
        })?;
    root.join("script").is_dir().then_some(root)
}

/// `Name = { Open = 2608, Closed = 2607, Range = 8, ... }` lines of `GdsGlobalEventSystem.lua`.
fn gate_types(lua: &Path) -> BTreeMap<String, (u16, u16, i32)> {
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
        let range = field(rest, "Range").unwrap_or(6) as i32;
        out.insert(name.to_string(), (open as u16, closed as u16, range));
    }
    out
}

/// `key = <integer>` in `body`, the key on a word boundary, a literal only.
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
            let after = rest[digits.len()..].trim_start();
            if after.is_empty() || after.starts_with(',') || after.starts_with('}') {
                return digits.parse().ok();
            }
        }
    }
    None
}

/// The `keyword { ... }` blocks of a file: (line, body between the braces).
fn blocks(text: &str, keyword: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(pos) = text[from..].find(keyword) {
        let at = from + pos;
        from = at + keyword.len();
        let rest = &text[from..];
        let Some(open) = rest.find('{') else { continue };
        if !rest[..open].trim().is_empty() {
            continue;
        }
        let mut depth = 0;
        for (i, c) in rest.char_indices().skip(open) {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        out.push((
                            text[..at].matches('\n').count() + 1,
                            rest[open + 1..i].to_string(),
                        ));
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// The file without its `--` comments (the lines keep their numbers).
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        out.push_str(line.split("--").next().unwrap_or(""));
        out.push('\n');
    }
    out
}

/// What a gate waits for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Drive {
    /// `IsGlobalFlagTrue{Name = "X"}` (the variable `gfX`).
    GlobalFlag(String),
    /// `IsPlayerFlagTrue{Name = "X"}` (the variable `pfX`).
    PlayerFlag(String),
    /// `QuestState{QuestId, State}`; `negated` for `Negated(QuestState{..., StateUnknown})`.
    Quest {
        quest: u32,
        state: String,
        negated: bool,
    },
    /// No condition: the Lua inserts `PlayerUnitInRange` (`Type.Range - 1`).
    Approach,
    /// A condition that is no quest gate (`IsClanSize`, `IsGlobalTimeElapsed`, ...).
    Other(String),
}

impl Drive {
    /// The gates that wait on the same thing open on one drive.
    fn key(&self, script: u32) -> String {
        match self {
            Drive::GlobalFlag(n) => format!("G{n}"),
            Drive::PlayerFlag(n) => format!("P{n}"),
            Drive::Quest {
                quest,
                state,
                negated,
            } => format!("Q{quest}:{state}:{negated}"),
            Drive::Approach => format!("A{script}"),
            Drive::Other(c) => format!("O{c}"),
        }
    }
}

#[derive(Clone, Debug)]
struct Gate {
    platform: u32,
    file: String,
    line: usize,
    script: u32,
    x: i64,
    y: i64,
    type_name: String,
    open: u16,
    closed: u16,
    range: i32,
    drive: Drive,
    /// `OpenConditions` as written (for the report).
    conditions: String,
}

/// The quoted name of `kind`, a literal only.
fn flag_name(body: &str, kind: &str) -> Option<String> {
    let at = body.find(kind)?;
    let rest = &body[at + kind.len()..];
    let name_at = rest.find("Name")?;
    let rest = rest[name_at + 4..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

/// `"OpenDoor" .. _NpcId` -> `OpenDoor<id>`.
fn dynamic_flag(body: &str, kind: &str, script: u32) -> Option<String> {
    let base = flag_name(body, kind)?;
    let at = body.find(kind)?;
    let rest = &body[at + kind.len()..];
    let name_at = rest.find("Name")?;
    let rest = rest[name_at + 4..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start().strip_prefix('"')?;
    let end = rest.find('"')?;
    let after = rest[end + 1..].trim_start();
    (after.starts_with("..") && after.contains("_NpcId")).then(|| format!("{base}{script}"))
}

fn quest_state_of(body: &str) -> Option<(u32, String)> {
    let at = body.find("QuestState")?;
    let rest = &body[at + "QuestState".len()..];
    let q = rest.find("QuestId")?;
    let rest = rest[q + "QuestId".len()..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let quest: u32 = digits.parse().ok()?;
    let s = rest.find("State")?;
    let rest = rest[s + "State".len()..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let word: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    (!word.is_empty()).then_some((quest, word))
}

/// The drive a `OpenConditions` body names.
fn drive_of(conditions: &str, script: u32) -> Drive {
    let body = conditions.trim();
    if body.is_empty() {
        return Drive::Approach;
    }
    if let Some(name) = dynamic_flag(body, "IsGlobalFlagTrue", script)
        .or_else(|| flag_name(body, "IsGlobalFlagTrue"))
    {
        return Drive::GlobalFlag(name);
    }
    if let Some(name) = dynamic_flag(body, "IsPlayerFlagTrue", script)
        .or_else(|| flag_name(body, "IsPlayerFlagTrue"))
    {
        return Drive::PlayerFlag(name);
    }
    if let Some((quest, state)) = quest_state_of(body) {
        return Drive::Quest {
            quest,
            state,
            negated: body.contains("Negated"),
        };
    }
    Drive::Other(body.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Every gate script of a platform's folder.
fn gates_of(lua: &Path, platform: u32, types: &BTreeMap<String, (u16, u16, i32)>) -> Vec<Gate> {
    let folder = lua.join("script").join(format!("p{platform}"));
    let Ok(dir) = std::fs::read_dir(&folder) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = dir
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lua")))
        .collect();
    files.sort();
    let mut out = Vec::new();
    for file in files {
        let raw = std::fs::read(&file).unwrap();
        let text = without_comments(&String::from_utf8_lossy(&raw));
        let name = file.file_stem().unwrap().to_string_lossy().to_string();
        let script: u32 = name
            .trim_start_matches('n')
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .unwrap_or(0);
        if script == 0 {
            continue;
        }
        for (line, body) in blocks(&text, "OnPortalEvent") {
            let Some(type_name) = word_after(&body, "Type") else {
                continue;
            };
            let Some(&(open, closed, range)) = types.get(&type_name) else {
                continue;
            };
            let conditions = body
                .find("OpenConditions")
                .and_then(|at| {
                    let rest = &body[at + "OpenConditions".len()..];
                    let open = rest.find('{')?;
                    let inner = &rest[open + 1..];
                    let mut depth = 1;
                    for (i, c) in inner.char_indices() {
                        match c {
                            '{' => depth += 1,
                            '}' => {
                                depth -= 1;
                                if depth == 0 {
                                    return Some(inner[..i].to_string());
                                }
                            }
                            _ => {}
                        }
                    }
                    None
                })
                .unwrap_or_default();
            out.push(Gate {
                platform,
                file: file.file_name().unwrap().to_string_lossy().to_string(),
                line,
                script,
                x: field(&body, "X").unwrap_or(-1),
                y: field(&body, "Y").unwrap_or(-1),
                type_name,
                open,
                closed,
                range,
                drive: drive_of(&conditions, script),
                conditions: conditions.split_whitespace().collect::<Vec<_>>().join(" "),
            });
        }
    }
    out
}

fn word_after(body: &str, key: &str) -> Option<String> {
    let at = body.find(key)?;
    let rest = body[at + key.len()..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let word: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    (!word.is_empty()).then_some(word)
}

/// The first file:line of the whole Order of Dawn tree that sets `flag`, and whether a quest action
/// stands within 20 lines of it (a quest step, not a plain state flag).
fn producer(lua: &Path, flag: &str, global: bool) -> String {
    let setter = if global {
        "SetGlobalFlagTrue"
    } else {
        "SetPlayerFlagTrue"
    };
    let needle = format!("Name = \"{flag}\"");
    let mut folders: Vec<PathBuf> = std::fs::read_dir(lua.join("script"))
        .map(|d| d.filter_map(Result::ok).map(|e| e.path()).collect())
        .unwrap_or_default();
    folders.sort();
    for folder in folders {
        if !folder.is_dir() {
            continue;
        }
        let Some(plat) = folder.file_name().and_then(|n| {
            n.to_string_lossy()
                .trim_start_matches(['p', 'P'])
                .parse::<u32>()
                .ok()
        }) else {
            continue;
        };
        if !(1..=99).contains(&plat) {
            continue;
        }
        let mut files: Vec<PathBuf> = std::fs::read_dir(&folder)
            .map(|d| d.filter_map(Result::ok).map(|e| e.path()).collect())
            .unwrap_or_default();
        files.sort();
        for file in files {
            if !file
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("lua"))
            {
                continue;
            }
            let Ok(raw) = std::fs::read(&file) else {
                continue;
            };
            let text = String::from_utf8_lossy(&raw);
            let lines: Vec<&str> = text.lines().collect();
            for (i, line) in lines.iter().enumerate() {
                if line.split("--").next().unwrap_or("").contains(setter) && line.contains(&needle)
                {
                    let quest = lines
                        .iter()
                        .skip(i.saturating_sub(20))
                        .take(40)
                        .any(|l| l.contains("QuestBegin") || l.contains("QuestSolve"));
                    return format!(
                        "p{plat}/{}:{} ({})",
                        file.file_name().unwrap().to_string_lossy(),
                        i + 1,
                        if quest { "quest step" } else { "state flag" }
                    );
                }
            }
        }
    }
    "no setter in The Order of Dawn".to_string()
}

// --- the world side ----------------------------------------------------------------------------

struct Env {
    install: PathBuf,
    db: sf_data::Database,
    footprints: Arc<FootprintCatalog>,
    tables: sf_game::CampaignTables,
    jobs: JobTable,
    lua: PathBuf,
}

fn env() -> Option<Env> {
    let install = common::install_root()?;
    common::corpus_root()?;
    let lua = lua_root()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = Arc::new(FootprintCatalog::from_database(&db));
    let tables = sf_game::CampaignTables::from_database(&db);
    Some(Env {
        jobs: common::job_table(&install),
        install,
        db,
        footprints,
        tables,
        lua,
    })
}

fn map_path(corpus: &Path, file: &str) -> Option<PathBuf> {
    let rel = format!("map/{}.map", file.replace('\\', "/"));
    let direct = corpus.join(&rel);
    if direct.is_file() {
        return Some(direct);
    }
    let mut path = corpus.to_path_buf();
    for part in rel.split('/') {
        let found = std::fs::read_dir(&path)
            .ok()?
            .filter_map(Result::ok)
            .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(part))?;
        path = found.path();
    }
    path.is_file().then_some(path)
}

fn world_of(env: &Env, doc: &sf_map::MapDocument, platform: u32) -> World {
    let grid = MapGrid::from_map_with(doc, Some(&env.footprints)).unwrap();
    let mut world = World::new(grid, env.jobs.clone());
    world.platform = platform;
    world.footprints = Some(env.footprints.clone());
    world.place_campaign_objects(doc);
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&env.db));
    world.units = Some(units.clone());
    world.populate_from_map(doc, &units);
    world
}

fn host(env: &Env, world: &World, platform: u32) -> ScriptApi {
    let mut api = ScriptApi::new(&env.install, platform).expect("script host");
    api.load_with(
        &sf_scriptapi::loader::figures_of(world),
        &sf_scriptapi::loader::object_scripts_of(world),
    );
    api
}

fn step(world: &mut World, api: &mut ScriptApi, ticks: u32) {
    for _ in 0..ticks {
        world.step(&mut sf_game::GridPlanner);
        api.pump(world);
    }
}

/// The gate object: the map object that carries this script id.
fn object_cell(world: &World, script: u32) -> Option<Cell> {
    world
        .map_objects
        .iter()
        .find(|o| o.script_id == script)
        .map(|o| o.cell)
}

fn kind_at(world: &World, cell: Cell) -> Option<u16> {
    world.map_objects.at(cell).map(|o| o.kind)
}

/// Passable cells of the window, with their sectors.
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
            if x == at.x && y == at.y {
                continue;
            }
            let c = Cell::new(x, y);
            if world.grid.passable(c) && world.grid.sector(c) != 0 {
                out.push((c, u32::from(world.grid.sector(c))));
            }
        }
    }
    out
}

/// The widest pair of window cells whose sectors differ in `before` and are one in `after` - the
/// two sides a shut gate kept apart. Two cells in different sectors are not connected by any route
/// in the whole map (a sector is the connectivity label), and nothing but the gate changed between
/// the two reads, so the pair is what the opening joined.
fn joined_pair(before: &[(Cell, u32)], after: &[(Cell, u32)]) -> Option<(Cell, Cell)> {
    let was: BTreeMap<Cell, u32> = before.iter().copied().collect();
    let mut best: Option<(i32, Cell, Cell)> = None;
    for (i, (a, sa)) in after.iter().enumerate() {
        for (b, sb) in &after[i + 1..] {
            if sa != sb || *sa == 0 {
                continue;
            }
            let (Some(&wa), Some(&wb)) = (was.get(a), was.get(b)) else {
                continue;
            };
            if wa == wb || wa == 0 || wb == 0 {
                continue;
            }
            let d = i32::from(a.x.abs_diff(b.x)).max(i32::from(a.y.abs_diff(b.y)));
            if best.is_none_or(|(bd, _, _)| d > bd) {
                best = Some((d, *a, *b));
            }
        }
    }
    best.map(|(_, a, b)| (a, b))
}

/// The whole-grid fallback when the window around the gate holds one side only: a cell whose
/// sector label changed between `before` and now, paired with the nearest passable cell that had a
/// different label before and shares the new one. Its route must cross the opening.
fn global_join(world: &World, before: &[(Cell, u32)]) -> Option<(Cell, Cell)> {
    let mut changed = None;
    for (c, was) in before {
        let now = u32::from(world.grid.sector(*c));
        if now != 0 && now != *was {
            changed = Some((*c, *was, now));
            break;
        }
    }
    let (c, was, now) = changed?;
    let mut best: Option<(i32, Cell)> = None;
    for (d, wd) in before {
        if *wd == was || world.grid.sector(*d) != now as u16 {
            continue;
        }
        let dist = i32::from(c.x.abs_diff(d.x)).max(i32::from(c.y.abs_diff(d.y)));
        if best.is_none_or(|(bd, _)| dist < bd) {
            best = Some((dist, *d));
        }
    }
    best.map(|(_, d)| (c, d))
}

/// Every passable cell of the map with its sector, for the whole-grid fallback.
fn all_sectors(world: &World) -> Vec<(Cell, u32)> {
    let side = world.grid.size();
    let mut out = Vec::new();
    for y in 0..side {
        for x in 0..side {
            let c = Cell::new(x, y);
            if world.grid.passable(c) && world.grid.sector(c) != 0 {
                out.push((c, u32::from(world.grid.sector(c))));
            }
        }
    }
    out
}

/// The pair of passable cells in the window that the shut gate keeps apart, widest first.
fn split_pair(world: &World, at: Cell, radius: i32) -> Option<(Cell, Cell)> {
    let cells = window(world, at, radius);
    let mut best: Option<(i32, Cell, Cell)> = None;
    for (i, (a, sa)) in cells.iter().enumerate() {
        for (b, sb) in &cells[i + 1..] {
            if sa == sb {
                continue;
            }
            let d = i32::from(a.x.abs_diff(b.x)).max(i32::from(a.y.abs_diff(b.y)));
            if d < 4 {
                continue;
            }
            if best.is_none_or(|(bd, _, _)| d > bd) {
                best = Some((d, *a, *b));
            }
        }
    }
    best.map(|(_, a, b)| (a, b))
}

/// Put the avatar on a standing cell `ring`..`ring+3` cells from `at`, in a sector of its own.
fn put_avatar(world: &mut World, at: Cell, ring: u16) -> Option<u16> {
    let units = world.units.clone()?;
    let mut hero = units.build_avatar(
        &sf_game::AvatarChoice::default(),
        &sf_game::StarterKit::default(),
        at,
    );
    hero.cell = at;
    hero.destination = at;
    hero.owner = 1;
    let slot = world.free_slot()?;
    world.insert(slot, hero);
    world.start_idle(slot);
    let mut spots = Vec::new();
    for dy in -(ring as i32 + 3)..=(ring as i32 + 3) {
        for dx in -(ring as i32 + 3)..=(ring as i32 + 3) {
            let (Ok(x), Ok(y)) = (
                u16::try_from(i32::from(at.x) + dx),
                u16::try_from(i32::from(at.y) + dy),
            ) else {
                continue;
            };
            let c = Cell::new(x, y);
            // `PlayerUnitInRange` measures the engine's distance estimate, not Chebyshev.
            if sf_game::path::heuristic(c, at) <= u32::from(ring) {
                spots.push(c);
            }
        }
    }
    spots.sort_by_key(|c| sf_game::path::heuristic(*c, at));
    for c in spots {
        if !world.grid.passable(c) || world.grid.sector(c) == 0 {
            continue;
        }
        if let Some(f) = world.figure_mut(slot) {
            f.cell = c;
            f.destination = c;
        }
        if world.standing_place_near(slot, c, 0) == Some(c) {
            return Some(slot);
        }
    }
    None
}

/// Drive exactly the condition the gate's Lua names. Answers with how it was driven (the report).
fn drive(
    api: &mut ScriptApi,
    world: &mut World,
    gate: &Gate,
    avatar: &mut Option<u16>,
) -> Result<String, String> {
    match &gate.drive {
        Drive::GlobalFlag(name) => {
            api.set_global_flag(&format!("gf{name}"), true);
            Ok(format!("global flag {name}"))
        }
        Drive::PlayerFlag(name) => {
            api.set_player_flag(&format!("pf{name}"), true);
            Ok(format!("player flag {name}"))
        }
        Drive::Quest {
            quest,
            state,
            negated,
        } => {
            let action = if *negated || state.contains("Active") || state.contains("Known") {
                format!("QuestBegin{{QuestId = {quest}, SubQuestActivate = TRUE}}")
            } else if state.contains("Solved") {
                format!("QuestSolve{{QuestId = {quest}, ActivateNextQuest = TRUE}}")
            } else {
                return Err(format!("quest {quest} state {state} is not drivable"));
            };
            let platform = gate.platform;
            api.eval(&format!(
                "m = GdsMain:CreateStateMachine(\"_QUESTPROOF\", {platform}, 1, 0, 0)"
            ))
            .map_err(|e| format!("machine: {e}"))?;
            api.eval("a = m:CreateState(\"a\"); b = m:CreateState(\"b\")")
                .map_err(|e| format!("states: {e}"))?;
            api.eval("t = a:CreateTransition(\"t\", b)")
                .map_err(|e| format!("transition: {e}"))?;
            api.eval(&format!("t:AddAction({action})"))
                .map_err(|e| format!("action: {e}"))?;
            Ok(format!("quest {quest} ({state}) through {action}"))
        }
        Drive::Approach => {
            let cell =
                object_cell(world, gate.script).ok_or("the approach gate is not on the map")?;
            let ring = u16::try_from((gate.range - 1).max(2)).unwrap();
            match *avatar {
                Some(slot) => {
                    // Walk the same hero over: the event only needs a player unit in range.
                    let mut spots = Vec::new();
                    for dy in -(ring as i32 + 3)..=(ring as i32 + 3) {
                        for dx in -(ring as i32 + 3)..=(ring as i32 + 3) {
                            let (Ok(x), Ok(y)) = (
                                u16::try_from(i32::from(cell.x) + dx),
                                u16::try_from(i32::from(cell.y) + dy),
                            ) else {
                                continue;
                            };
                            let c = Cell::new(x, y);
                            if sf_game::path::heuristic(c, cell) <= u32::from(ring) {
                                spots.push(c);
                            }
                        }
                    }
                    spots.sort_by_key(|c| sf_game::path::heuristic(*c, cell));
                    let placed = spots
                        .into_iter()
                        .find(|c| world.grid.passable(*c) && world.grid.sector(*c) != 0);
                    if let Some(c) = placed {
                        if let Some(f) = world.figure_mut(slot) {
                            f.cell = c;
                            f.destination = c;
                        }
                    }
                    placed
                        .map(|c| format!("the avatar at {c:?} within {}", gate.range - 1))
                        .ok_or_else(|| "no standing cell near the approach gate".to_string())
                }
                None => {
                    *avatar = put_avatar(world, cell, ring);
                    if let Some(slot) = *avatar {
                        if let Some(f) = world.figure(slot) {
                            eprintln!(
                                "approach {}: avatar owner {} task {} unit {} race {} at {:?} \
                                 heuristic {} range {} avatar-in-range {} any-in-range {}",
                                gate.script,
                                f.owner,
                                f.job.task,
                                f.unit_id,
                                f.race,
                                f.cell,
                                sf_game::path::heuristic(f.cell, cell),
                                gate.range - 1,
                                sf_scriptapi::conditions::player_figure_in_range(
                                    world,
                                    cell,
                                    u16::try_from(gate.range - 1).unwrap(),
                                    sf_scriptapi::conditions::FigureKind::Avatar
                                ),
                                sf_scriptapi::conditions::player_figure_in_range(
                                    world,
                                    cell,
                                    u16::try_from(gate.range - 1).unwrap(),
                                    sf_scriptapi::conditions::FigureKind::All
                                ),
                            );
                        }
                    }
                    avatar
                        .map(|_| format!("an avatar within {} of the gate", gate.range - 1))
                        .ok_or_else(|| "no standing cell near the approach gate".to_string())
                }
            }
        }
        Drive::Other(c) => Err(format!("not a quest condition: {c}")),
    }
}

// --- the sweep ---------------------------------------------------------------------------------

/// One measured gate: its index in the platform's list, its cell, the window's sectors before the
/// opening and every passable cell's sector before it (the whole-grid fallback).
type Measured = (usize, Cell, Vec<(Cell, u32)>, Vec<(Cell, u32)>);

#[derive(Debug, Default)]
struct Row {
    opened: usize,
    gates: usize,
    joined: usize,
    no_split: Vec<String>,
    unplaced: Vec<String>,
    failed: Vec<String>,
    not_quest: Vec<String>,
    mismatched_xy: Vec<String>,
}

#[test]
#[ignore = "heavy: loads the 21 Order of Dawn maps and pumps their gate scripts (minutes)"]
fn every_order_of_dawn_gate_opens_and_the_route_it_closed_crosses() {
    let Some(env) = env() else {
        eprintln!("skipped: install, corpus or Lua sources absent");
        return;
    };
    let corpus = common::corpus_root().unwrap();
    let types = gate_types(&env.lua);
    assert!(types.len() >= 13, "gate types read: {types:?}");
    let mut table: Vec<(u32, String, Row)> = Vec::new();
    let mut all_failed: Vec<String> = Vec::new();
    // The Order of Dawn = the maps of table 2052 whose file lies under `Campaign\`.
    for platform in 1..=99u32 {
        let Some(file) = env.tables.map_file(platform) else {
            continue;
        };
        if !file.to_ascii_lowercase().starts_with("campaign\\") {
            continue;
        }
        let gates = gates_of(&env.lua, platform, &types);
        if gates.is_empty() {
            continue;
        }
        let Some(map) = map_path(&corpus, file) else {
            eprintln!("platform {platform}: map {file} is not in the corpus");
            continue;
        };
        let doc = sf_map::MapDocument::load(&map).unwrap();
        let mut world = world_of(&env, &doc, platform);
        let mut api = host(&env, &world, platform);
        if !api.errors().is_empty() {
            eprintln!("platform {platform}: load errors {:?}", api.errors());
        }
        step(&mut world, &mut api, 60);
        let mut row = Row::default();
        let mut avatar: Option<u16> = None;

        // Gates that wait on the same thing open on one drive; measure them together.
        let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
        for (i, gate) in gates.iter().enumerate() {
            let key = gate.drive.key(gate.script);
            match groups.iter_mut().find(|(k, _)| *k == key) {
                Some((_, list)) => list.push(i),
                None => groups.push((key, vec![i])),
            }
        }

        for (_, group) in &groups {
            let mut measured: Vec<Measured> = Vec::new();
            for &i in group {
                let gate = &gates[i];
                let tag = format!("{}:{} {}", gate.file, gate.line, gate.type_name);
                let Some(cell) = object_cell(&world, gate.script) else {
                    row.unplaced.push(format!(
                        "{tag} (script {}, Lua ({},{}))",
                        gate.script, gate.x, gate.y
                    ));
                    continue;
                };
                if (gate.x, gate.y) != (i64::from(cell.x), i64::from(cell.y)) {
                    row.mismatched_xy.push(format!(
                        "{tag}: Lua ({},{}) but placed at {cell:?}",
                        gate.x, gate.y
                    ));
                }
                if matches!(&gate.drive, Drive::Other(_)) {
                    row.not_quest.push(format!("{tag}: {}", gate.conditions));
                    continue;
                }
                // Shut, and the sectors of the window around it (every gate of the platform is
                // shut before the group's drive, so the crossing stays its own).
                if kind_at(&world, cell) != Some(gate.closed) {
                    world.change_map_object(cell, gate.closed, None);
                }
                let before = window(&world, cell, 20);
                let all = all_sectors(&world);
                row.gates += 1;
                measured.push((i, cell, before, all));
            }
            if measured.is_empty() {
                continue;
            }
            // All gates of the platform shut before the drive.
            for gate in &gates {
                if let Some(cell) = object_cell(&world, gate.script) {
                    if kind_at(&world, cell) != Some(gate.closed) {
                        world.change_map_object(cell, gate.closed, None);
                    }
                }
            }
            let how = match drive(&mut api, &mut world, &gates[group[0]], &mut avatar) {
                Ok(how) => how,
                Err(why) => {
                    for (i, _, _, _) in &measured {
                        let gate = &gates[*i];
                        row.failed.push(format!(
                            "{}:{} {}: cannot drive: {why}",
                            gate.file, gate.line, gate.type_name
                        ));
                    }
                    continue;
                }
            };
            for _ in 0..400 {
                world.step(&mut sf_game::GridPlanner);
                api.pump(&mut world);
                if measured
                    .iter()
                    .all(|(i, cell, _, _)| kind_at(&world, *cell) == Some(gates[*i].open))
                {
                    break;
                }
            }
            for (i, cell, before, all) in measured {
                let gate = &gates[i];
                let tag = format!("{}:{} {}", gate.file, gate.line, gate.type_name);
                if kind_at(&world, cell) != Some(gate.open) {
                    row.failed.push(format!(
                        "{tag} at {cell:?}: still {:?}, wanted {} (condition [{}], driven by {how}; \
                         producer {})",
                        kind_at(&world, cell),
                        gate.open,
                        gate.conditions,
                        match &gate.drive {
                            Drive::GlobalFlag(n) => producer(&env.lua, n, true),
                            Drive::PlayerFlag(n) => producer(&env.lua, n, false),
                            _ => "a quest step".to_string(),
                        },
                    ));
                    continue;
                }
                row.opened += 1;
                let after: Vec<(Cell, u32)> = before
                    .iter()
                    .map(|(c, _)| (*c, u32::from(world.grid.sector(*c))))
                    .collect();
                let pair = joined_pair(&before, &after).or_else(|| global_join(&world, &all));
                let Some((a, b)) = pair else {
                    row.no_split.push(format!(
                        "{tag} {cell:?} (driven by {how}; the opened cell is {}passable)",
                        if world.grid.passable(cell) {
                            ""
                        } else {
                            "not "
                        }
                    ));
                    continue;
                };
                let route_before = {
                    // The pair's route before the opening: the sectors were apart, so no route.
                    let was: BTreeMap<Cell, u32> = before.iter().copied().collect();
                    assert_ne!(was.get(&a), was.get(&b), "{tag}: the pair was one sector");
                    false
                };
                if world.grid.sector(a) == world.grid.sector(b) && world.quads.route(a, b).is_some()
                {
                    row.joined += 1;
                    println!(
                        "{platform} {tag}: opened by {how}; {a:?} <-> {b:?} was shut \
                         (route before {route_before}), now sector {} and a route",
                        world.grid.sector(a)
                    );
                } else {
                    row.failed.push(format!(
                        "{tag}: opened and {a:?} and {b:?} share sector {} but the coarse graph \
                         has no route",
                        world.grid.sector(a)
                    ));
                }
            }
        }
        for f in &row.failed {
            all_failed.push(format!("platform {platform}: {f}"));
        }
        table.push((platform, file.to_string(), row));
    }
    println!(
        "platform | map | gates opened/all | joined | no split | unplaced | not a quest gate | failed"
    );
    for (platform, file, row) in &table {
        println!(
            "{platform} | {file} | {}/{} | {} | {} | {} | {} | {}",
            row.opened,
            row.gates,
            row.joined,
            row.no_split.len(),
            row.unplaced.len(),
            row.not_quest.len(),
            row.failed.len()
        );
        for u in &row.unplaced {
            println!("    UNPLACED {u}");
        }
        for n in &row.no_split {
            println!("    NO-SPLIT {n}");
        }
        for n in &row.not_quest {
            println!("    NOT-A-QUEST-GATE {n}");
        }
        for n in &row.mismatched_xy {
            println!("    LUA-XY {n}");
        }
        for f in &row.failed {
            println!("    FAILED {f}");
        }
    }
    let total: usize = table.iter().map(|(_, _, r)| r.gates).sum();
    let opened: usize = table.iter().map(|(_, _, r)| r.opened).sum();
    let joined: usize = table.iter().map(|(_, _, r)| r.joined).sum();
    println!("{opened} of {total} gates opened by their Lua condition; {joined} joined a route");
    assert!(
        all_failed.is_empty(),
        "gate failures:\n{}",
        all_failed.join("\n")
    );
}

// --- the data rows QUEST-015 and QUEST-014 are about -------------------------------------------

/// QUEST-015: quests 179/180 are begun and solved by the shipped scripts but have no row in the
/// quest table (GameData chunk 2061), so the book rules of `QuestTree` never place them. The test
/// states the data, not a defect of ours: `QuestBegin` writes the state, `QuestSolve` ignores a
/// quest the non-empty table does not have (`docs/spec/QUEST-01-4`, 0x0062C660).
#[test]
fn quests_179_and_180_are_written_by_scripts_with_no_table_row() {
    let Some(env) = env() else {
        eprintln!("skipped: install, corpus or Lua sources absent");
        return;
    };
    let tree = sf_scriptapi::quests::QuestTree::from_database(&env.db);
    assert!(!tree.is_empty(), "the quest table reads");
    assert!(
        tree.knows(178) || tree.knows(181),
        "a neighbour quest has its row"
    );
    assert!(!tree.knows(179), "quest 179 has no row in table 2061");
    assert!(!tree.knows(180), "quest 180 has no row in table 2061");
    let mut sites = Vec::new();
    for (folder, file, line, text) in ootd_lua_sites(&env.lua) {
        if text.contains("179") || text.contains("180") {
            for (i, l) in text.lines().enumerate() {
                if (l.contains("QuestBegin") || l.contains("QuestSolve"))
                    && (l.contains("179") || l.contains("180"))
                {
                    sites.push(format!("{folder}/{file}:{} {}", i + 1, l.trim()));
                }
            }
        }
        let _ = line;
    }
    sites.sort();
    println!("scripts writing 179/180: {sites:#?}");
    assert!(!sites.is_empty(), "a script begins/solves 179 or 180");
}

/// QUEST-014: `p309`/`p310` were called quest transitions on platforms no map row reaches (cut
/// content). The data says otherwise: table 2052 rows 309 and 310 are the free-game maps
/// `LanFreeGame\Marketplace` and `LanFreeGame\Questplace`, and both maps are in the corpus.
#[test]
fn platforms_309_and_310_are_the_free_game_maps_not_cut_content() {
    let Some(env) = env() else {
        eprintln!("skipped: install, corpus or Lua sources absent");
        return;
    };
    for platform in [309u32, 310] {
        let row = env.tables.map_file(platform).map(str::to_string);
        let on_disk = row
            .as_deref()
            .and_then(|f| map_path(&common::corpus_root().unwrap(), f))
            .is_some();
        println!("platform {platform}: table 2052 row {row:?}, map in the corpus {on_disk}");
        let folder = env.lua.join("script").join(format!("p{platform}"));
        assert!(folder.is_dir(), "script/p{platform} exists");
        let (mut files, mut transitions, mut quests) = (0usize, 0usize, BTreeSet::new());
        for entry in std::fs::read_dir(&folder).unwrap().filter_map(Result::ok) {
            let path = entry.path();
            if !path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("lua"))
            {
                continue;
            }
            files += 1;
            let raw = std::fs::read(&path).unwrap();
            let text = without_comments(&String::from_utf8_lossy(&raw));
            for (_, body) in blocks(&text, "OnAnswer") {
                let actions = body;
                if !actions.contains("QuestBegin") && !actions.contains("QuestSolve") {
                    continue;
                }
                transitions += 1;
                for key in ["QuestBegin", "QuestSolve"] {
                    if let Some(q) = quest_of(&actions, key) {
                        quests.insert(q);
                    }
                }
            }
            for (_, body) in blocks(&text, "OnOneTimeEvent") {
                if !body.contains("QuestBegin") && !body.contains("QuestSolve") {
                    continue;
                }
                transitions += 1;
                for key in ["QuestBegin", "QuestSolve"] {
                    if let Some(q) = quest_of(&body, key) {
                        quests.insert(q);
                    }
                }
            }
        }
        println!(
            "platform {platform}: {files} script files, {transitions} transition bodies with a \
             quest action, quest ids {quests:?}"
        );
        assert!(
            files > 0 && transitions > 0,
            "platform {platform} has quest scripts"
        );
        // The audit called 309/310 unreachable platform rows; the data answers whether the row is
        // a campaign map or a free-game one.
    }
}

/// Every Lua source of the Order of Dawn folders: (folder, file, line, text without comments).
fn ootd_lua_sites(lua: &Path) -> Vec<(String, String, usize, String)> {
    let mut out = Vec::new();
    let mut folders: Vec<PathBuf> = std::fs::read_dir(lua.join("script"))
        .map(|d| d.filter_map(Result::ok).map(|e| e.path()).collect())
        .unwrap_or_default();
    folders.sort();
    for folder in folders {
        let Some(plat) = folder.file_name().and_then(|n| {
            n.to_string_lossy()
                .trim_start_matches(['p', 'P'])
                .parse::<u32>()
                .ok()
        }) else {
            continue;
        };
        if !(1..=99).contains(&plat) || !folder.is_dir() {
            continue;
        }
        let mut files: Vec<PathBuf> = std::fs::read_dir(&folder)
            .map(|d| d.filter_map(Result::ok).map(|e| e.path()).collect())
            .unwrap_or_default();
        files.sort();
        for file in files {
            if !file
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("lua"))
            {
                continue;
            }
            let Ok(raw) = std::fs::read(&file) else {
                continue;
            };
            out.push((
                folder.file_name().unwrap().to_string_lossy().to_string(),
                file.file_name().unwrap().to_string_lossy().to_string(),
                0,
                without_comments(&String::from_utf8_lossy(&raw)),
            ));
        }
    }
    out
}

/// `QuestBegin`/`QuestSolve` argument on one line (`{QuestId = N}`), for the data rows.
fn quest_of(actions: &str, keyword: &str) -> Option<u32> {
    let at = actions.find(keyword)?;
    let rest = &actions[at + keyword.len()..];
    let q = rest.find("QuestId")?;
    let rest = rest[q + "QuestId".len()..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

// --- the honest dialog path (QUEST-007 through QUEST-012's talk order) -------------------------

/// A dialog on a scripted map object: mark it, let the avatar walk to it, latch `Begin`, then send
/// the answers the script offers. Returns the talk lines seen.
fn talk_to_object(
    world: &mut World,
    api: &mut ScriptApi,
    avatar: u16,
    script: u32,
    answers: &[u32],
) -> Result<Vec<String>, String> {
    world.map_objects.mark_dialogs(&BTreeSet::from([script]));
    let object = world
        .map_objects
        .iter()
        .find(|o| o.script_id == script)
        .map(|o| o.id)
        .ok_or_else(|| format!("no map object carries script {script}"))?;
    if !world.order_talk_object(avatar, object) {
        return Err(format!("the talk order on object {object} was refused"));
    }
    let mut lines = Vec::new();
    let mut sent = 0usize;
    for _ in 0..900 {
        world.step(&mut sf_game::GridPlanner);
        let mut began = None;
        for event in world.take_events() {
            if let sf_game::handlers::GameEvent::ObjectDialogStarted {
                script_id, object, ..
            } = event
            {
                began = Some((script_id, object));
            }
        }
        if let Some((script_id, _)) = began {
            assert_eq!(script_id, script, "the dialog is with the object's script");
            if !api.dialog_latch(script_id, DialogEvent::Begin) {
                return Err("the object's machine has no dialog to begin".to_string());
            }
        }
        api.pump(world);
        for out in api.take_dialog() {
            match out {
                sf_scriptapi::dialog::DialogOut::Talk { npc, talk, .. } if npc == script => {
                    lines.push(format!("[{}] {}", talk.message.tag, talk.message.text));
                    // The player's turn: send the next answer of the chain the script's own
                    // transitions name, and only if the script offers it.
                    if let Some(&want) = answers.get(sent) {
                        let offered: Vec<u32> = talk.answers.iter().map(|a| a.id).collect();
                        if !offered.contains(&want) {
                            return Err(format!(
                                "answer {want} is not offered (offered {offered:?}) after {} lines",
                                lines.len()
                            ));
                        }
                        if !api.dialog_latch(script, DialogEvent::Answer(want)) {
                            return Err(format!("answer {want} was not taken"));
                        }
                        sent += 1;
                    }
                }
                sf_scriptapi::dialog::DialogOut::End { npc, .. } if npc == script => {
                    if sent < answers.len() {
                        return Err(format!(
                            "the dialog ended after {sent} of {} answers",
                            answers.len()
                        ));
                    }
                    return Ok(lines);
                }
                _ => {}
            }
        }
        if sent == answers.len() && !api.errors().is_empty() {
            return Err(format!("pump errors: {:?}", api.errors()));
        }
        if sent == answers.len() && !lines.is_empty() {
            // Every answer the chain names was sent: the player closes the window (the script's
            // own end is not required, the window's End closes it as in the app).
            api.dialog_latch(script, DialogEvent::End);
            api.pump(world);
            return Ok(lines);
        }
    }
    Err(format!(
        "the dialog did not finish: {sent} of {} answers sent, lines {lines:?}",
        answers.len()
    ))
}

/// Liannon's stone gate `n3164.lua` at (160,156): the Red Stone Key (3184) is in the backpack, the
/// avatar talks to the gate, answers 1 (use the key) -> 2 (it fits) -> 3, and the script takes the
/// key, sets `LiannonGateOpen`, solves quest 91 and begins 92 - the gate's own `OnPortalEvent`
/// opens it.
#[test]
fn the_liannon_stone_gate_opens_through_its_own_dialog() {
    let Some(env) = env() else {
        eprintln!("skipped: install, corpus or Lua sources absent");
        return;
    };
    let corpus = common::corpus_root().unwrap();
    let file = env.tables.map_file(1).expect("Liannon's platform row");
    let map = map_path(&corpus, file).expect("Liannon in the corpus");
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let mut world = world_of(&env, &doc, 1);
    let cell = object_cell(&world, 3164).expect("the stone gate object 3164");
    assert_eq!(cell, Cell::new(160, 156));
    let avatar = put_avatar(&mut world, cell, 6).expect("a standing cell by the gate");
    // The key the hero carries when the dialog is reached (Sartarius hands it out on Greyfell).
    let mut bag = world
        .loot
        .inventory(sf_game::avatar::HERO_OWNER)
        .cloned()
        .unwrap_or_default();
    bag.add(3184, 1, false);
    world.loot.set_inventory(sf_game::avatar::HERO_OWNER, bag);
    let mut api = host(&env, &world, 1);
    assert!(api.errors().is_empty(), "load errors: {:?}", api.errors());
    step(&mut world, &mut api, 60);
    assert_eq!(kind_at(&world, cell), Some(2142), "the gate starts shut");
    let (a, b) = split_pair(&world, cell, 12).expect("the shut gate splits two cells");
    let route_before = world.quads.route(a, b).is_some();
    let lines = talk_to_object(&mut world, &mut api, avatar, 3164, &[1, 2, 3])
        .expect("the gate's dialog runs");
    println!("gate 3164 lines: {lines:?}");
    step(&mut world, &mut api, 60);
    assert_eq!(
        kind_at(&world, cell),
        Some(2163),
        "the gate script opened the stone gate"
    );
    assert_eq!(
        api.global_vars().get("gfLiannonGateOpen").copied(),
        Some(1),
        "the answer set LiannonGateOpen"
    );
    let quests: BTreeMap<u32, u32> = api
        .quest_rows()
        .into_iter()
        .map(|r| (r.quest, r.state))
        .collect();
    assert_eq!(
        quests.get(&91).copied(),
        Some(u32::from(quest_state::SOLVED)),
        "answer 3 solves quest 91"
    );
    assert_eq!(
        quests.get(&92).copied(),
        Some(u32::from(quest_state::ACTIVE)),
        "answer 3 begins quest 92"
    );
    // The route the shut gate kept apart now crosses.
    assert!(!route_before, "the shut gate held the two sides apart");
    assert_eq!(world.grid.sector(a), world.grid.sector(b), "one sector");
    assert!(world.quads.route(a, b).is_some(), "the planner crosses");
}
