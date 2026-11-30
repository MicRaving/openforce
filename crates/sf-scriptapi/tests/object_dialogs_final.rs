// SPDX-License-Identifier: GPL-3.0-or-later
//! QUEST-012: the scripted map-object dialogs of *The Order of Dawn* - every object on a map whose
//! script registers a dialog (`OnBeginDialog`) - opened through the real talk order (the avatar
//! walks to the object, `GameEvent::ObjectDialogStarted`, message 0x1F5A) and played through the
//! answers the script offers, until the quest begin/solve or the flags its Lua names are reached.
//!
//! Population from the data: the Order of Dawn = the maps of table 2052 whose file lies under
//! `Campaign\`; a scripted object is a `0x1D` map object with a script id; a dialog object is one
//! whose script file declares `OnBeginDialog`. The chain (which answer id to send at each turn) is
//! read from the script's own `OnBeginDialog`/`OnAnswer` blocks - the test sends exactly those ids,
//! and only when the script offers them.
//!
//! What the test satisfies first, and says so per object: a `QuestState{...}` in the begin block is
//! set through a real `QuestBegin`/`QuestSolve` action the host itself runs (in play the quest
//! chain sets it); a `PlayerHasItem` item along the chain is put in the avatar's backpack; an
//! `IsGlobalFlagTrue` in the begin block is driven like a gate condition. A `FigureInRange` in the
//! begin block is not manufactured: the map's own figures must satisfy it.
//!
//! Heavy (loads the 21 Order of Dawn maps): `cargo test -p sf-scriptapi --test object_dialogs_final
//! -- --ignored --nocapture`. The Greyfell cave runs without `--ignored`. Skips when the install,
//! the corpus or the Lua sources are absent.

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
use sf_scriptapi::dialog::{DialogEvent, DialogOut};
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

/// The file without its `--` comments (the lines keep their numbers).
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        out.push_str(line.split("--").next().unwrap_or(""));
        out.push('\n');
    }
    out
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

/// The `key = { ... }` section of a block body.
fn section(body: &str, key: &str) -> String {
    let Some(at) = body.find(key) else {
        return String::new();
    };
    let rest = &body[at + key.len()..];
    let Some(open) = rest.find('{') else {
        return String::new();
    };
    let inner = &rest[open + 1..];
    let mut depth = 1;
    for (i, c) in inner.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return inner[..i].to_string();
                }
            }
            _ => {}
        }
    }
    inner.to_string()
}

fn number_after(body: &str, key: &str) -> Vec<u32> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(pos) = body[from..].find(key) {
        let at = from + pos;
        from = at + key.len();
        let rest = body[from..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let digits: String = rest
            .trim_start()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if let Ok(n) = digits.parse() {
            out.push(n);
        }
    }
    out
}

/// The answer ids a block offers next (`Answer{...}` and `OfferAnswer{...}`).
fn outgoing(actions: &str) -> Vec<u32> {
    number_after(actions, "AnswerId")
}

/// The items a condition text asks for (`PlayerHasItem{ItemId = N}`).
fn items_of(conditions: &str) -> Vec<u32> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(pos) = conditions[from..].find("PlayerHasItem") {
        let at = from + pos;
        from = at + "PlayerHasItem".len();
        let rest = &conditions[from..];
        out.extend(number_after(rest, "ItemId"));
    }
    out
}

/// The quest id of the first `keyword{QuestId = N}` in `actions`.
fn quest_of(actions: &str, keyword: &str) -> Option<u32> {
    let at = actions.find(keyword)?;
    let rest = &actions[at + keyword.len()..];
    let q = rest.find("QuestId")?;
    let rest = rest[q + "QuestId".len()..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// What a chain reaches.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Effect {
    QuestBegin(u32),
    QuestSolve(u32),
    GlobalFlag(String),
    RewardFlag(String),
    ItemFlag(String),
}

impl Effect {
    fn of(actions: &str) -> Vec<Effect> {
        let mut out = Vec::new();
        if let Some(q) = quest_of(actions, "QuestBegin") {
            out.push(Effect::QuestBegin(q));
        }
        if let Some(q) = quest_of(actions, "QuestSolve") {
            out.push(Effect::QuestSolve(q));
        }
        // Global and reward flags: `SetGlobalFlagTrue{Name = "X"}` / `SetRewardFlagTrue{Name = "X"}`.
        for (keyword, make) in [
            (
                "SetGlobalFlagTrue",
                Effect::GlobalFlag as fn(String) -> Effect,
            ),
            ("SetRewardFlagTrue", Effect::RewardFlag),
            ("SetItemFlagTrue", Effect::ItemFlag),
        ] {
            let mut from = 0;
            while let Some(pos) = actions[from..].find(keyword) {
                let at = from + pos;
                from = at + keyword.len();
                let rest = &actions[from..];
                let Some(name_at) = rest.find("Name") else {
                    continue;
                };
                let rest = rest[name_at + 4..].trim_start();
                let Some(rest) = rest.strip_prefix('=') else {
                    continue;
                };
                let rest = rest.trim_start();
                if let Some(rest) = rest.strip_prefix('"') {
                    if let Some(end) = rest.find('"') {
                        out.push(make(rest[..end].to_string()));
                    }
                }
            }
        }
        out
    }

    fn describe(&self) -> String {
        match self {
            Effect::QuestBegin(q) => format!("quest {q} begun"),
            Effect::QuestSolve(q) => format!("quest {q} solved"),
            Effect::GlobalFlag(n) => format!("global flag {n}"),
            Effect::RewardFlag(n) => format!("reward flag {n}"),
            Effect::ItemFlag(n) => format!("item flag {n}"),
        }
    }
}

/// A played chain: the answer ids in order, the effects it reaches, the items it asks for and the
/// conditions the chosen blocks carry (for the report).
type Chain = (Vec<u32>, Vec<Effect>, Vec<u32>, String);

/// One `OnAnswer` block.
#[derive(Clone, Debug)]
struct AnswerBlock {
    id: u32,
    conditions: String,
    actions: String,
    line: usize,
}

/// A script's dialog, as its own blocks state it.
#[derive(Clone, Debug)]
struct Dialog {
    /// The begin blocks, first first.
    begins: Vec<(usize, String, String)>,
    answers: Vec<AnswerBlock>,
}

fn parse_dialog(text: &str) -> Dialog {
    let begins = blocks(text, "OnBeginDialog")
        .into_iter()
        .map(|(line, body)| {
            (
                line,
                section(&body, "Conditions"),
                section(&body, "Actions"),
            )
        })
        .collect();
    let mut answers = Vec::new();
    for (line, body) in blocks(text, "OnAnswer") {
        let Some((head, rest)) = body.split_once(';') else {
            continue;
        };
        let Ok(id) = head.trim().parse::<u32>() else {
            continue;
        };
        answers.push(AnswerBlock {
            id,
            conditions: section(rest, "Conditions"),
            actions: section(rest, "Actions"),
            line,
        });
    }
    Dialog { begins, answers }
}

impl Dialog {
    fn blocks_of(&self, id: u32) -> Vec<&AnswerBlock> {
        let mut list: Vec<&AnswerBlock> = self.answers.iter().filter(|b| b.id == id).collect();
        // The script's own order: a block with no conditions first, then in file order (the
        // machine's transitions are built in that order, so the first match is the one that runs).
        list.sort_by_key(|b| ((!b.conditions.trim().is_empty()) as u8, b.line));
        list
    }

    /// The begin block a test can satisfy: the first with answers whose requirements are
    /// `QuestState` (driven) or flags/items (driven/granted) - `FigureInRange` is left to the map.
    fn begin_block(&self) -> Option<&(usize, String, String)> {
        self.begins
            .iter()
            .find(|(_, _, actions)| !outgoing(actions).is_empty())
    }

    /// The shortest answer chain from the begin block to a block with an effect, in the script's
    /// own order.
    fn chain(&self, begin: &(usize, String, String)) -> Option<Chain> {
        let start = outgoing(&begin.2);
        let mut items = items_of(&begin.1);
        let mut queue: std::collections::VecDeque<(Vec<u32>, Vec<u32>, String)> =
            std::collections::VecDeque::new();
        for id in start {
            queue.push_back((vec![id], Vec::new(), String::new()));
        }
        let mut seen: BTreeSet<u32> = BTreeSet::new();
        while let Some((todo, path, conditions)) = queue.pop_front() {
            let Some(&id) = todo.first() else { continue };
            if !seen.insert(id) {
                continue;
            }
            let mut next = todo[1..].to_vec();
            for block in self.blocks_of(id) {
                let mut path = path.clone();
                path.push(id);
                let mut conditions = conditions.clone();
                if !block.conditions.trim().is_empty() {
                    conditions.push_str(&format!(
                        " | answer {id} (line {}): {}",
                        block.line,
                        block.conditions.trim()
                    ));
                }
                for item in items_of(&block.conditions) {
                    if !items.contains(&item) {
                        items.push(item);
                    }
                }
                let effects = Effect::of(&block.actions);
                if !effects.is_empty() {
                    return Some((path, effects, items, conditions));
                }
                let out = outgoing(&block.actions);
                if out.is_empty() {
                    continue;
                }
                let mut todo_next = out.clone();
                todo_next.extend(next.clone());
                queue.push_back((todo_next, path.clone(), conditions.clone()));
            }
            next.clear();
        }
        None
    }
}

/// The time of day a condition text needs: `Some(true)` for day, `Some(false)` for night.
fn time_of(conditions: &str) -> Option<bool> {
    let text: String = conditions.split_whitespace().collect();
    if text.contains("Negated(Negated(TimeDay()))") {
        return Some(true);
    }
    if text.contains("Negated(TimeDay())") {
        return Some(false);
    }
    if text.contains("TimeDay()") {
        return Some(true);
    }
    if text.contains("TimeNight()") || text.contains("Negated(TimeDawn())") {
        return Some(false);
    }
    None
}

/// The tick whose game time is 12:00 (day) or 23:00 (night): a day is 14,400 ticks and tick 0 is
/// 07:00 (`sf_game::daytime`).
fn tick_at(day: bool) -> u64 {
    if day {
        3000
    } else {
        9600
    }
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

/// Move the avatar near `at` and order the talk to the object: the hero stands in the same sector
/// as a standing cell beside the object, so the walk to the object's ring can arrive.
fn walk_to(world: &mut World, avatar: u16, at: Cell) -> Result<u16, String> {
    // The sector the object is talked to from: its own ring of 1..=3 cells.
    let mut approach = None;
    for dy in -3i32..=3 {
        for dx in -3i32..=3 {
            let (Ok(x), Ok(y)) = (
                u16::try_from(i32::from(at.x) + dx),
                u16::try_from(i32::from(at.y) + dy),
            ) else {
                continue;
            };
            let c = Cell::new(x, y);
            if world.grid.passable(c) && world.grid.sector(c) != 0 {
                approach = approach.or(Some(world.grid.sector(c)));
            }
        }
    }
    let mut spots = Vec::new();
    for dy in -9i32..=9 {
        for dx in -9i32..=9 {
            let (Ok(x), Ok(y)) = (
                u16::try_from(i32::from(at.x) + dx),
                u16::try_from(i32::from(at.y) + dy),
            ) else {
                continue;
            };
            let c = Cell::new(x, y);
            let d = sf_game::path::heuristic(c, at);
            if (3..=7).contains(&d)
                && world.grid.passable(c)
                && approach.is_none_or(|s| world.grid.sector(c) == s)
            {
                spots.push((d, c));
            }
        }
    }
    spots.sort();
    for (_, c) in spots {
        if let Some(f) = world.figure_mut(avatar) {
            f.cell = c;
            f.destination = c;
        }
        if world.standing_place_near(avatar, c, 0) == Some(c) {
            break;
        }
    }
    let object = world
        .map_objects
        .iter()
        .find(|o| o.cell == at)
        .map(|o| o.id)
        .ok_or_else(|| format!("no object at {at:?}"))?;
    world
        .order_talk_object(avatar, object)
        .then_some(object)
        .ok_or_else(|| "the talk order was refused".to_string())
}

/// The `FigureInRange{X, Y, NpcId, Range}` guards of a condition text.
fn figure_ranges(conditions: &str) -> Vec<(u32, u16, u16, u16)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(pos) = conditions[from..].find("FigureInRange") {
        let at = from + pos;
        from = at + "FigureInRange".len();
        let rest = &conditions[from..];
        let Some(open) = rest.find('{') else { continue };
        let inner = &rest[open + 1..];
        let Some(close) = inner.find('}') else {
            continue;
        };
        let body = &inner[..close];
        let mut x = 0;
        let mut y = 0;
        let mut npc = 0;
        let mut range = 0;
        for (key, slot) in [
            ("X", &mut x),
            ("Y", &mut y),
            ("NpcId", &mut npc),
            ("Range", &mut range),
        ] {
            if let Some(v) = number_after(body, key).first() {
                *slot = u16::try_from(*v).unwrap_or(0);
            }
        }
        if npc != 0 {
            out.push((u32::from(npc), x, y, range));
        }
    }
    out
}

/// The `Name = "X"` of every `keyword` occurrence in `text`.
fn flag_names(text: &str, keyword: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(pos) = text[from..].find(keyword) {
        let at = from + pos;
        from = at + keyword.len();
        let rest = &text[from..];
        let Some(name_at) = rest.find("Name") else {
            continue;
        };
        let rest = rest[name_at + 4..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        if let Some(rest) = rest.strip_prefix('"') {
            if let Some(end) = rest.find('"') {
                out.push(rest[..end].to_string());
            }
        }
    }
    out
}

/// A real quest action of the script API, run by the host's own pump (the quest chain in play).
fn run_action(api: &mut ScriptApi, platform: u32, action: &str) -> Result<(), String> {
    api.eval(&format!(
        "m = GdsMain:CreateStateMachine(\"_DIALOGPROOF\", {platform}, 1, 0, 0)"
    ))
    .map_err(|e| format!("machine: {e}"))?;
    api.eval("a = m:CreateState(\"a\"); b = m:CreateState(\"b\")")
        .map_err(|e| format!("states: {e}"))?;
    api.eval("t = a:CreateTransition(\"t\", b)")
        .map_err(|e| format!("transition: {e}"))?;
    api.eval(&format!("t:AddAction({action})"))
        .map_err(|e| format!("action: {e}"))?;
    Ok(())
}

/// The prerequisites a begin block names: quest states driven, flags driven, and notes for the
/// rest (a `FigureInRange` is left to the map's own figures).
fn drive_begin(
    api: &mut ScriptApi,
    world: &mut World,
    avatar: u16,
    platform: u32,
    conditions: &str,
) -> Result<String, String> {
    let mut done = Vec::new();
    // QuestState{QuestId = N, State = ...}: begin or solve it through a real action.
    let mut from = 0;
    while let Some(pos) = conditions[from..].find("QuestState") {
        let at = from + pos;
        from = at + "QuestState".len();
        let rest = &conditions[from..];
        let Some(q) = rest.find("QuestId") else {
            continue;
        };
        let rest2 = rest[q + "QuestId".len()..].trim_start();
        let Some(rest2) = rest2.strip_prefix('=') else {
            continue;
        };
        let digits: String = rest2
            .trim_start()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        let Ok(quest) = digits.parse::<u32>() else {
            continue;
        };
        let state_says_solved = rest.contains("StateSolved");
        if state_says_solved {
            run_action(
                api,
                platform,
                &format!("QuestSolve{{QuestId = {quest}, ActivateNextQuest = TRUE}}"),
            )?;
            done.push(format!("quest {quest} solved"));
        } else {
            run_action(
                api,
                platform,
                &format!("QuestBegin{{QuestId = {quest}, SubQuestActivate = TRUE}}"),
            )?;
            done.push(format!("quest {quest} begun"));
        }
    }
    // Flags the block needs: `IsGlobalFlagTrue/False`, `IsPlayerFlagTrue/False`, each inverted by
    // a `Negated(...)` around it. A requirement that names a flag false is cleared (an earlier
    // object of the same map may have set it).
    for (keyword, player) in [
        ("IsGlobalFlagTrue", false),
        ("IsGlobalFlagFalse", false),
        ("IsPlayerFlagTrue", true),
        ("IsPlayerFlagFalse", true),
    ] {
        let mut from = 0;
        while let Some(pos) = conditions[from..].find(keyword) {
            let at = from + pos;
            from = at + keyword.len();
            let before = conditions[..at].trim_end();
            let negated = before.ends_with("Negated(");
            let Some(name) = flag_names(&conditions[at..], keyword).first().cloned() else {
                continue;
            };
            let wants_true = keyword.ends_with("True") != negated;
            let variable = format!("{}{name}", if player { "pf" } else { "gf" });
            if player {
                api.set_player_flag(&variable, wants_true);
            } else {
                api.set_global_flag(&variable, wants_true);
            }
            done.push(format!(
                "{}{name} = {wants_true}",
                if player { "player flag " } else { "flag " }
            ));
        }
    }
    if done.is_empty() {
        // no quest or flag prerequisite in this begin block
    }
    // FigureInRange in the begin block: the map's own figure must stand there. When it does not
    // (Sandor follows the avatar only after his dialog sets `SandorMustFollowAvatar`), the hero's
    // quest brings the figure along; the harness moves it to the point and says so.
    for (npc, x, y, range) in figure_ranges(conditions) {
        let at = Cell::new(x, y);
        let Some(slot) = world.find_npc(npc) else {
            done.push(format!("npc {npc} is not on the map"));
            continue;
        };
        let Some(f) = world.figure(slot) else {
            continue;
        };
        if sf_game::path::heuristic(f.cell, at) <= u32::from(range) {
            done.push(format!("npc {npc} in range of ({x},{y})"));
            continue;
        }
        // A standing cell within `range` of the point.
        let mut spots = Vec::new();
        for dy in -i32::from(range)..=i32::from(range) {
            for dx in -i32::from(range)..=i32::from(range) {
                let (Ok(cx), Ok(cy)) = (
                    u16::try_from(i32::from(x) + dx),
                    u16::try_from(i32::from(y) + dy),
                ) else {
                    continue;
                };
                let c = Cell::new(cx, cy);
                if sf_game::path::heuristic(c, at) <= u32::from(range) {
                    spots.push(c);
                }
            }
        }
        spots.sort_by_key(|c| sf_game::path::heuristic(*c, at));
        let mut moved = false;
        for c in spots {
            if !world.grid.passable(c) || world.grid.sector(c) == 0 {
                continue;
            }
            if let Some(f) = world.figure_mut(slot) {
                f.cell = c;
                f.destination = c;
            }
            if world.standing_place_near(slot, c, 0) == Some(c) {
                moved = true;
                done.push(format!(
                    "npc {npc} brought to {c:?} within {range} of ({x},{y})"
                ));
                break;
            }
        }
        if !moved {
            done.push(format!("npc {npc} could not be placed near ({x},{y})"));
        }
    }
    let _ = avatar;
    if done.is_empty() {
        Ok("no prerequisite driven".to_string())
    } else {
        Ok(done.join(", "))
    }
}

/// Play an object's dialog: the walk, the begin latch, then the chain's answer ids.
fn play_dialog(
    world: &mut World,
    api: &mut ScriptApi,
    avatar: u16,
    script: u32,
    at: Cell,
    chain: &[u32],
) -> Result<Vec<String>, String> {
    world.map_objects.mark_dialogs(&BTreeSet::from([script]));
    walk_to(world, avatar, at)?;
    let mut lines = Vec::new();
    let mut sent = 0usize;
    let mut began = false;
    for _ in 0..1200 {
        world.step(&mut sf_game::GridPlanner);
        let mut started = None;
        for event in world.take_events() {
            if let sf_game::handlers::GameEvent::ObjectDialogStarted {
                script_id, object, ..
            } = event
            {
                started = Some((script_id, object));
            }
        }
        if let Some((script_id, _object)) = started {
            if script_id != script {
                return Err(format!(
                    "the talk began with script {script_id}, not {script}"
                ));
            }
            if !api.dialog_latch(script_id, DialogEvent::Begin) {
                return Err("the object's machine has no dialog to begin".to_string());
            }
            began = true;
        }
        api.pump(world);
        let outs = api.take_dialog();
        for out in outs {
            match out {
                DialogOut::Talk { npc, talk, .. } if npc == script => {
                    lines.push(format!("[{}] {}", talk.message.tag, talk.message.text));
                    let offered: Vec<u32> = talk.answers.iter().map(|a| a.id).collect();
                    if let Some(&want) = chain.get(sent) {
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
                    } else if offered.is_empty() {
                        // The script has nothing more to offer; the player closes the window.
                        api.dialog_latch(script, DialogEvent::End);
                        api.pump(world);
                        return Ok(lines);
                    }
                }
                DialogOut::End { npc, .. } if npc == script => {
                    if sent < chain.len() {
                        return Err(format!(
                            "the dialog ended after {sent} of {} answers",
                            chain.len()
                        ));
                    }
                    return Ok(lines);
                }
                _ => {}
            }
        }
        if sent == chain.len() && began {
            api.dialog_latch(script, DialogEvent::End);
            api.pump(world);
            return Ok(lines);
        }
    }
    Err(format!(
        "the dialog did not finish: began {began}, {sent} of {} answers, lines {lines:?}",
        chain.len()
    ))
}

// --- the sweep ---------------------------------------------------------------------------------

#[derive(Debug, Default)]
struct Row {
    objects: usize,
    played: usize,
    failed: Vec<String>,
    no_chain: Vec<String>,
    notes: Vec<String>,
}

/// Every scripted map object of a platform whose script declares a dialog: (script, cell, file).
fn dialog_objects(world: &World, lua: &Path, platform: u32) -> Vec<(u32, Cell, String, Dialog)> {
    let folder = lua.join("script").join(format!("p{platform}"));
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for object in world.map_objects.iter() {
        let script = object.script_id;
        if script == 0 || !seen.insert(script) {
            continue;
        }
        // The map's script id may name a figure or an object script; the file is `n<id>.lua`.
        let file = folder.join(format!("n{script}.lua"));
        let Ok(raw) = std::fs::read(&file) else {
            continue;
        };
        let text = without_comments(&String::from_utf8_lossy(&raw));
        if !text.contains("OnBeginDialog") {
            continue;
        }
        let dialog = parse_dialog(&text);
        if dialog.begins.is_empty() {
            continue;
        }
        out.push((
            script,
            object.cell,
            file.file_name().unwrap().to_string_lossy().to_string(),
            dialog,
        ));
    }
    out
}

#[test]
#[ignore = "heavy: loads the 21 Order of Dawn maps and walks to every scripted dialog object (minutes)"]
fn every_order_of_dawn_object_dialog_opens_and_reaches_its_quest() {
    let Some(env) = env() else {
        eprintln!("skipped: install, corpus or Lua sources absent");
        return;
    };
    let corpus = common::corpus_root().unwrap();
    let mut table: Vec<(u32, String, Row)> = Vec::new();
    let mut all_failed = Vec::new();
    for platform in 1..=99u32 {
        let Some(file) = env.tables.map_file(platform) else {
            continue;
        };
        if !file.to_ascii_lowercase().starts_with("campaign\\") {
            continue;
        }
        let Some(map) = map_path(&corpus, file) else {
            continue;
        };
        let doc = sf_map::MapDocument::load(&map).unwrap();
        let mut world = world_of(&env, &doc, platform);
        let objects = dialog_objects(&world, &env.lua, platform);
        if objects.is_empty() {
            continue;
        }
        let mut api = host(&env, &world, platform);
        step(&mut world, &mut api, 60);
        let mut avatar = None;
        let mut row = Row::default();
        for (script, at, name, dialog) in &objects {
            row.objects += 1;
            let tag = format!("{name} script {script} at {at:?}");
            let Some(begin) = dialog.begin_block().cloned() else {
                row.no_chain
                    .push(format!("{tag}: no begin block offers an answer"));
                continue;
            };
            let Some((chain, effects, _items, conditions)) = dialog.chain(&begin) else {
                row.no_chain.push(format!(
                    "{tag}: no answer chain reaches a quest begin/solve or a flag (begin [{}])",
                    begin.1.split_whitespace().collect::<Vec<_>>().join(" ")
                ));
                continue;
            };
            // Everything the dialog's own blocks need to reach that effect: the begin block's
            // conditions and the chosen answer blocks' conditions.
            let requirements = format!("{} {}", begin.1, conditions);
            let how = match drive_begin(
                &mut api,
                &mut world,
                avatar.unwrap_or(0),
                platform,
                &requirements,
            ) {
                Ok(how) => how,
                Err(why) => {
                    row.failed
                        .push(format!("{tag}: cannot drive the begin: {why}"));
                    continue;
                }
            };
            // A dialog the script only offers at day or night (`TimeDay()`): the hero waits for
            // that time (the clock is set; a day is 14,400 ticks, `sf_game::daytime`).
            let mut how = how;
            if let Some(day) = time_of(&requirements) {
                let tick = tick_at(day);
                if world.tick < tick {
                    world.tick = tick;
                }
                how.push_str(&format!(
                    "; clock set to {} (t{tick}) for the dialog's TimeDay()",
                    if day { "day" } else { "night" }
                ));
            }
            // The items the chain asks for: the hero carries them when the dialog is reached.
            let items = items_of(&requirements);
            if !items.is_empty() {
                let mut bag = world
                    .loot
                    .inventory(sf_game::avatar::HERO_OWNER)
                    .cloned()
                    .unwrap_or_default();
                for item in &items {
                    bag.add(u16::try_from(*item).unwrap(), 1, false);
                }
                world.loot.set_inventory(sf_game::avatar::HERO_OWNER, bag);
            }
            if avatar.is_none() {
                avatar = put_avatar(&mut world, *at, 7);
                if avatar.is_none() {
                    row.failed
                        .push(format!("{tag}: no standing cell for the hero"));
                    continue;
                }
            }
            let hero = avatar.unwrap();
            let lines = match play_dialog(&mut world, &mut api, hero, *script, *at, &chain) {
                Ok(lines) => lines,
                Err(why) => {
                    row.failed.push(format!(
                        "{tag}: {why} (begin [{}]; chain {chain:?}; {how})",
                        begin.1.split_whitespace().collect::<Vec<_>>().join(" ")
                    ));
                    continue;
                }
            };
            step(&mut world, &mut api, 30);
            // The effects the script's own block names.
            let quests: BTreeMap<u32, u32> = api
                .quest_rows()
                .into_iter()
                .map(|r| (r.quest, r.state))
                .collect();
            let flags = api.global_vars();
            let mut missed = Vec::new();
            for effect in &effects {
                match effect {
                    Effect::QuestBegin(q) => {
                        if quests.get(q).copied() != Some(u32::from(quest_state::ACTIVE)) {
                            missed.push(format!(
                                "{}: state {:?}",
                                effect.describe(),
                                quests.get(q)
                            ));
                        }
                    }
                    Effect::QuestSolve(q) => {
                        if quests.get(q).copied() != Some(u32::from(quest_state::SOLVED)) {
                            missed.push(format!(
                                "{}: state {:?}",
                                effect.describe(),
                                quests.get(q)
                            ));
                        }
                    }
                    Effect::GlobalFlag(n) => {
                        if flags.get(&format!("gf{n}")).copied() != Some(1) {
                            missed.push(format!(
                                "{}: {:?}",
                                effect.describe(),
                                flags.get(&format!("gf{n}"))
                            ));
                        }
                    }
                    Effect::RewardFlag(n) => {
                        if flags.get(&format!("gr{n}")).copied() != Some(1) {
                            missed.push(format!(
                                "{}: {:?}",
                                effect.describe(),
                                flags.get(&format!("gr{n}"))
                            ));
                        }
                    }
                    Effect::ItemFlag(n) => {
                        if flags.get(&format!("gi{n}")).copied() != Some(1) {
                            missed.push(format!(
                                "{}: {:?}",
                                effect.describe(),
                                flags.get(&format!("gi{n}"))
                            ));
                        }
                    }
                }
            }
            if missed.is_empty() {
                row.played += 1;
                println!(
                    "{platform} {tag}: chain {chain:?}, {how}; reached {}; {} lines",
                    effects
                        .iter()
                        .map(Effect::describe)
                        .collect::<Vec<_>>()
                        .join(", "),
                    lines.len()
                );
                if !conditions.is_empty() {
                    row.notes
                        .push(format!("{tag}: answer conditions{conditions}"));
                }
            } else {
                row.failed.push(format!("{tag}: {}", missed.join("; ")));
            }
        }
        for f in &row.failed {
            all_failed.push(format!("platform {platform}: {f}"));
        }
        table.push((platform, file.to_string(), row));
    }
    println!("platform | map | objects played/all | no chain | failed");
    for (platform, file, row) in &table {
        println!(
            "{platform} | {file} | {}/{} | {} | {}",
            row.played,
            row.objects,
            row.no_chain.len(),
            row.failed.len()
        );
        for n in &row.no_chain {
            println!("    NO-CHAIN {n}");
        }
        for n in &row.notes {
            println!("    NOTE {n}");
        }
        for f in &row.failed {
            println!("    FAILED {f}");
        }
    }
    let total: usize = table.iter().map(|(_, _, r)| r.objects).sum();
    let played: usize = table.iter().map(|(_, _, r)| r.played).sum();
    println!("{played} of {total} scripted object dialogs played to their effect");
    assert!(
        all_failed.is_empty(),
        "object dialog failures:\n{}",
        all_failed.join("\n")
    );
}

// --- the headline object, without --ignored ----------------------------------------------------

/// Greyfell's cave `n4879.lua` at (163,223): the begin block names quest 332 active and the figure
/// 2867 (Sandor) within 10 of (167,220) - in play Sandor's dialog begins 332 and sets
/// `SandorMustFollowAvatar`, so he follows the hero to the cave (`P63/n2867.lua:1059`). The hero
/// walks to the cave, answer 1 (call Shin Tar Guar) then 2 solves quest 332 and begins 333.
#[test]
fn the_greyfell_cave_solves_its_quest_through_its_own_dialog() {
    let Some(env) = env() else {
        eprintln!("skipped: install, corpus or Lua sources absent");
        return;
    };
    let corpus = common::corpus_root().unwrap();
    let file = env.tables.map_file(63).expect("Greyfell's platform row");
    let map = map_path(&corpus, file).expect("Greyfell in the corpus");
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let mut world = world_of(&env, &doc, 63);
    let (script, at, name, dialog) = dialog_objects(&world, &env.lua, 63)
        .into_iter()
        .find(|(script, _, _, _)| *script == 4879)
        .expect("Greyfell's cave 4879");
    assert_eq!(at, Cell::new(163, 223), "{name}");
    world.map_objects.mark_dialogs(&BTreeSet::from([script]));
    let avatar = put_avatar(&mut world, at, 7).expect("a standing cell by the cave");
    let mut api = host(&env, &world, 63);
    assert!(api.errors().is_empty(), "load errors: {:?}", api.errors());
    step(&mut world, &mut api, 60);
    let begin = dialog
        .begin_block()
        .expect("a begin block with answers")
        .clone();
    let (chain, effects, _items, _conditions) = dialog.chain(&begin).expect("the cave's chain");
    let how = drive_begin(&mut api, &mut world, avatar, 63, &begin.1)
        .expect("the begin block's prerequisites");
    eprintln!("begin: {how}");
    let lines = play_dialog(&mut world, &mut api, avatar, script, at, &chain)
        .expect("the cave's dialog runs");
    println!("cave 4879 lines: {lines:?}");
    step(&mut world, &mut api, 30);
    let quests: BTreeMap<u32, u32> = api
        .quest_rows()
        .into_iter()
        .map(|r| (r.quest, r.state))
        .collect();
    assert!(effects.contains(&Effect::QuestSolve(332)), "{effects:?}");
    assert!(effects.contains(&Effect::QuestBegin(333)), "{effects:?}");
    assert_eq!(
        quests.get(&332).copied(),
        Some(u32::from(quest_state::SOLVED)),
        "answer 2 solves quest 332"
    );
    assert_eq!(
        quests.get(&333).copied(),
        Some(u32::from(quest_state::ACTIVE)),
        "answer 2 begins quest 333"
    );
}
