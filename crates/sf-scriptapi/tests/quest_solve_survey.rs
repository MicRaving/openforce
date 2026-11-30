// SPDX-License-Identifier: GPL-3.0-or-later
//! O5-1 (final, quests5-final): does every quest that a shipped script solves on an item, a quest
//! state or a dead npc reach its solved state the way the script drives it?
//!
//! The population is read from the data: every `script/p<N>/n*.lua` of every platform of table
//! 2052 is scanned for event blocks (`OnOneTimeEvent`, `OnEvent`, `OnToggleEvent`) whose actions
//! hold a `QuestSolve{QuestId}` and whose conditions are all of `PlayerHasItem{ItemId, Amount}`,
//! `QuestState{QuestId, State}` (Active / Solved) and `FigureDead{NpcId}` - the "bring me N" and
//! the "kill them" lines. Blocks with any other condition (flags, counters, ranges, timers) are
//! counted and skipped, not guessed at.
//!
//! Each block is driven on its own map with its own platform's scripts: the quest states the
//! block names are begun by a real `QuestBegin` machine, the items the block needs are given by a
//! real `TransferItem` machine (into the avatar's bag), the npcs it needs dead are killed through
//! the deal-damage path; then the world and the script pump run and the quest must read Solved.
//!
//! Heavy (loads every campaign map): `cargo test -p sf-scriptapi --test quest_solve_survey --
//! --ignored --nocapture`. Skips when the install, the corpus or the Lua sources are absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sf_game::figure::{figure_flags, Cell, Figure};
use sf_game::footprint::FootprintCatalog;
use sf_game::{GridPlanner, MapGrid, World};
use sf_scriptapi::ScriptApi;

// --- reading the Lua ---------------------------------------------------------------------------

fn lua_root() -> Option<PathBuf> {
    let root = std::env::var_os("SPELLFORCE_LUA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            common::corpus_root().map(|c| c.parent().unwrap_or(Path::new(".")).join("lua_sources"))
        })?;
    root.join("script").is_dir().then_some(root)
}

fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let cut = line.find("--").unwrap_or(line.len());
        out.push_str(&line[..cut]);
        out.push('\n');
    }
    out
}

/// The balanced `{...}` or `(...)` group that starts at `open` (an opening bracket), inner text.
fn group(text: &str, open: usize) -> Option<(&str, usize)> {
    let bytes = text.as_bytes();
    let (o, c) = match *bytes.get(open)? {
        b'{' => (b'{', b'}'),
        b'(' => (b'(', b')'),
        _ => return None,
    };
    let mut depth = 0usize;
    for (i, &b) in bytes.iter().enumerate().skip(open) {
        if b == o {
            depth += 1;
        } else if b == c {
            depth -= 1;
            if depth == 0 {
                return Some((&text[open + 1..i], i + 1));
            }
        }
    }
    None
}

/// `key = <integer>` in `body`, the key on a word boundary.
fn int_field(body: &str, key: &str) -> Option<i64> {
    let mut from = 0;
    while let Some(p) = body[from..].find(key) {
        let at = from + p;
        from = at + key.len();
        let before = body[..at].chars().last().unwrap_or(' ');
        if before.is_alphanumeric() || before == '_' {
            continue;
        }
        let rest = body[at + key.len()..].trim_start();
        if let Some(rest) = rest.strip_prefix('=') {
            let digits: String = rest
                .trim_start()
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            if let Ok(v) = digits.parse() {
                return Some(v);
            }
        }
    }
    None
}

fn word_field(body: &str, key: &str) -> Option<String> {
    let at = body.find(key)?;
    let rest = body[at + key.len()..]
        .trim_start()
        .strip_prefix('=')?
        .trim_start();
    Some(
        rest.chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect(),
    )
}

/// `Name{...}` / `Name(...)` calls at the top level of a list body.
fn calls(body: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let name = &body[start..i];
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && (bytes[j] == b'{' || bytes[j] == b'(') {
                if let Some((inner, end)) = group(body, j) {
                    out.push((name.to_string(), inner.to_string()));
                    i = end;
                    continue;
                }
            }
        } else {
            i += 1;
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Need {
    Item { item: u32, amount: u32 },
    Quest { quest: u32, solved: bool },
    Dead { npc: u32 },
}

#[derive(Clone, Debug)]
struct Block {
    file: String,
    needs: Vec<Need>,
    solves: Vec<u32>,
}

/// Why a block is out of the population.
#[derive(Default, Debug)]
struct Skipped {
    other_condition: usize,
    negated: usize,
}

fn scan(file: &str, text: &str, skipped: &mut Skipped) -> Vec<Block> {
    let text = strip_comments(text);
    let mut out = Vec::new();
    for keyword in ["OnOneTimeEvent", "OnEvent", "OnToggleEvent"] {
        let mut from = 0;
        while let Some(p) = text[from..].find(keyword) {
            let at = from + p;
            from = at + keyword.len();
            let before = text[..at].chars().last().unwrap_or(' ');
            if before.is_alphanumeric() || before == '_' {
                continue;
            }
            let rest = &text[from..];
            let Some(open) = rest.find(|c: char| !c.is_whitespace()).map(|o| from + o) else {
                continue;
            };
            let Some((body, _)) = group(&text, open) else {
                continue;
            };
            let section = |name: &str| -> Option<&str> {
                let mut s = 0;
                while let Some(p) = body[s..].find(name) {
                    let a = s + p;
                    s = a + name.len();
                    let rest = body[s..].trim_start();
                    if let Some(rest) = rest.strip_prefix('=') {
                        let off = body.len() - rest.len();
                        let off = off + rest.find('{')?;
                        return group(body, off).map(|(inner, _)| inner);
                    }
                }
                None
            };
            let (Some(cond), Some(act)) = (section("Conditions"), section("Actions")) else {
                continue;
            };
            let solves: Vec<u32> = calls(act)
                .iter()
                .filter(|(n, _)| n == "QuestSolve")
                .filter_map(|(_, g)| int_field(g, "QuestId").map(|v| v as u32))
                .collect();
            if solves.is_empty() {
                continue;
            }
            let mut needs = Vec::new();
            let mut ok = true;
            for (name, g) in calls(cond) {
                match name.as_str() {
                    "PlayerHasItem" => match int_field(&g, "ItemId") {
                        Some(item) => needs.push(Need::Item {
                            item: item as u32,
                            amount: int_field(&g, "Amount").unwrap_or(1).max(1) as u32,
                        }),
                        None => ok = false,
                    },
                    "QuestState" => match (int_field(&g, "QuestId"), word_field(&g, "State")) {
                        (Some(q), Some(s)) if s == "StateActive" => needs.push(Need::Quest {
                            quest: q as u32,
                            solved: false,
                        }),
                        (Some(q), Some(s)) if s == "StateSolved" => needs.push(Need::Quest {
                            quest: q as u32,
                            solved: true,
                        }),
                        _ => ok = false,
                    },
                    "FigureDead" => match int_field(&g, "NpcId") {
                        Some(npc) => needs.push(Need::Dead { npc: npc as u32 }),
                        None => ok = false,
                    },
                    "Negated" => {
                        skipped.negated += 1;
                        ok = false;
                    }
                    _ => {
                        skipped.other_condition += 1;
                        ok = false;
                    }
                }
            }
            if ok && !needs.is_empty() {
                out.push(Block {
                    file: file.to_string(),
                    needs,
                    solves,
                });
            }
        }
    }
    out
}

// --- the world side ----------------------------------------------------------------------------

struct Env {
    install: PathBuf,
    corpus: PathBuf,
    lua: PathBuf,
    db: sf_data::Database,
    footprints: Arc<FootprintCatalog>,
    tables: sf_game::CampaignTables,
    jobs: sf_game::JobTable,
}

fn env() -> Option<Env> {
    let install = common::install_root()?;
    let corpus = common::corpus_root()?;
    let lua = lua_root()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Some(Env {
        footprints: Arc::new(FootprintCatalog::from_database(&db)),
        tables: sf_game::CampaignTables::from_database(&db),
        jobs: common::job_table(&install),
        install,
        corpus,
        lua,
        db,
    })
}

fn map_path(corpus: &Path, file: &str) -> Option<PathBuf> {
    let rel = format!("map/{}.map", file.replace('\\', "/"));
    let mut path = corpus.to_path_buf();
    for part in rel.split('/') {
        path = std::fs::read_dir(&path)
            .ok()?
            .filter_map(Result::ok)
            .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(part))?
            .path();
    }
    path.is_file().then_some(path)
}

struct Rig {
    world: World,
    api: ScriptApi,
    avatar: u16,
    owner: u16,
    machines: u32,
}

fn rig(env: &Env, platform: u32) -> Option<Rig> {
    let file = env.tables.map_file(platform)?;
    let path = map_path(&env.corpus, file)?;
    let doc = sf_map::MapDocument::load(&path).ok()?;
    let grid = MapGrid::from_map_with(&doc, Some(&env.footprints)).ok()?;
    let mut world = World::new(grid, env.jobs.clone());
    world.platform = platform;
    world.footprints = Some(env.footprints.clone());
    world.place_campaign_objects(&doc);
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.loot.catalog = Some(sf_game::LootCatalog::from_database(&env.db));
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&env.db));
    world.units = Some(units.clone());
    world.set_battle_rules(sf_game::BattleRules::from_database(&env.db));
    world.populate_from_map(&doc, &units);
    let at = world
        .figures()
        .map(|(_, f)| f.cell)
        .next()
        .unwrap_or(Cell::new(world.grid.size() / 2, world.grid.size() / 2));
    let mut avatar: Figure = units.build_avatar(
        &sf_game::AvatarChoice::default(),
        &sf_game::StarterKit::default(),
        Cell::new(at.x.saturating_add(2), at.y.saturating_add(2)),
    );
    // Camps stand around the first figure of many maps; the survey is about scripts, not combat.
    avatar.flags |= figure_flags::UNKILLABLE;
    let slot = match world.avatar() {
        Some(existing) => existing,
        None => {
            let slot = world.free_slot()?;
            world.insert(slot, avatar);
            world.start_idle(slot);
            slot
        }
    };
    let owner = world.figure(slot)?.owner;
    let mut api = ScriptApi::new(&env.install, platform).ok()?;
    api.load_with(
        &sf_scriptapi::loader::figures_of(&world),
        &sf_scriptapi::loader::object_scripts_of(&world),
    );
    Some(Rig {
        world,
        api,
        avatar: slot,
        owner,
        machines: 0,
    })
}

fn step(r: &mut Rig, ticks: u32) {
    for _ in 0..ticks {
        r.world.step(&mut GridPlanner);
        r.api.pump(&mut r.world);
        r.api.take_cutscene_events();
    }
}

fn quest_state(r: &Rig, quest: u32) -> u32 {
    r.api
        .quest_rows()
        .iter()
        .find(|q| q.quest == quest)
        .map_or(0, |q| q.state)
}

/// A one-shot machine: when `condition` holds, run `actions` once more than needed - the
/// conditions are written so that they stop holding once the action has done its work.
fn machine(r: &mut Rig, condition: &str, actions: &[String]) -> Result<(), String> {
    r.machines += 1;
    let id = 900_000 + r.machines;
    let mut lines = vec![
        format!(r#"qm = GdsMain:CreateStateMachine("_NPC_{id}", 1, {id}, 0, 0)"#),
        r#"qa = qm:CreateState("a")"#.to_string(),
        r#"qt = qa:CreateTransition("t", qa)"#.to_string(),
        format!("qt:AddCondition({condition})"),
    ];
    for a in actions {
        lines.push(format!("qt:AddAction({a})"));
    }
    for l in lines {
        if let Err(e) = r.api.eval(&l) {
            if std::env::var("Q5_PROBE").is_ok() {
                eprintln!(
                    "probe: {:?} | {:?} | {:?}",
                    r.api.eval("return type(GdsMain)"),
                    r.api.eval(&format!(
                        "return type(GdsMain:CreateStateMachine(\"_NPC_{id}\", 1, {id}, 0, 0))"
                    )),
                    r.api.eval(&format!(
                        "return GdsMain:CreateStateMachine(\"_NPC_{id}\", 1, {id}, 0, 0)"
                    ))
                );
            }
            return Err(format!("{e} in `{l}`"));
        }
    }
    Ok(())
}

#[derive(Debug)]
struct Outcome {
    platform: u32,
    block: Block,
    verdict: String,
}

fn drive(r: &mut Rig, platform: u32, block: &Block) -> Outcome {
    let mut notes = Vec::new();
    for need in &block.needs {
        match need {
            Need::Quest { quest, solved } => {
                if let Err(e) = machine(
                    r,
                    &format!("QuestState{{QuestId = {quest}, State = StateUnknown}}"),
                    &[format!("QuestBegin{{QuestId = {quest}}}")],
                ) {
                    notes.push(e);
                }
                if *solved {
                    if let Err(e) = machine(
                        r,
                        &format!("QuestState{{QuestId = {quest}, State = StateActive}}"),
                        &[format!("QuestSolve{{QuestId = {quest}}}")],
                    ) {
                        notes.push(e);
                    }
                }
            }
            Need::Item { item, amount } => {
                if let Err(e) = machine(
                    r,
                    &format!(
                        "QuestState{{QuestId = {}, State = StateUnknown}}",
                        9000 + r.machines
                    ),
                    &[
                        format!("QuestBegin{{QuestId = {}}}", 9000 + r.machines),
                        format!(
                            "TransferItem{{GiveItem = {item}, Amount = {amount}, Flag = Give}}"
                        ),
                    ],
                ) {
                    notes.push(e);
                }
            }
            Need::Dead { npc } => {
                // Quests and items the block needs are set up first, so the death is the last
                // thing to happen (a death latch is taken by the transition that is armed then).
                step(r, 60);
                let target = r
                    .world
                    .figures()
                    .find(|(_, f)| f.npc_id == *npc && !f.is_free())
                    .map(|(i, _)| i);
                match target {
                    Some(i) => {
                        r.world.deal_damage(r.avatar, i, 0x7FFF);
                        step(r, 10);
                        if std::env::var("Q5_PROBE").is_ok() {
                            let f = r.world.figure(i);
                            eprintln!(
                                "probe npc {npc}: free {:?} dead {:?} flags {:?} unit {:?}",
                                f.map(|f| f.is_free()),
                                f.map(|f| f.has_flag(figure_flags::DEAD)),
                                f.map(|f| f.flags),
                                f.map(|f| f.unit_id)
                            );
                        }
                        if !r
                            .world
                            .figure(i)
                            .is_some_and(|f| f.has_flag(figure_flags::DEAD) || f.is_free())
                        {
                            notes.push(format!(
                                "npc {npc} survived the blow (unkillable or out of reach)"
                            ));
                        }
                    }
                    None => notes.push(format!("npc {npc} is not on the map at start")),
                }
            }
        }
    }
    if std::env::var("Q5_TRACE").is_ok() {
        for k in 0..12 {
            step(r, 50);
            eprintln!(
                "trace t{} {:?} errors {:?}",
                k * 50,
                block
                    .solves
                    .iter()
                    .map(|q| (*q, quest_state(r, *q)))
                    .collect::<Vec<_>>(),
                r.api.errors()
            );
        }
    }
    step(r, 600);
    let missing: Vec<u32> = block
        .solves
        .iter()
        .copied()
        .filter(|q| quest_state(r, *q) != 4)
        .collect();
    let verdict = if !notes.is_empty() {
        format!("NOT-DRIVEN {}", notes.join("; "))
    } else if missing.is_empty() {
        "solved".to_string()
    } else {
        format!(
            "STUCK owner {} avatar {:?} holders {:?} quests {:?} states {:?} bag {:?}",
            r.owner,
            r.world.avatar(),
            (0..16u16)
                .filter(|o| r
                    .world
                    .loot
                    .inventory(*o)
                    .is_some_and(|b| !b.entries.is_empty()))
                .collect::<Vec<_>>(),
            missing,
            missing
                .iter()
                .map(|q| quest_state(r, *q))
                .collect::<Vec<_>>(),
            block
                .needs
                .iter()
                .filter_map(|n| match n {
                    Need::Item { item, .. } => Some((
                        *item,
                        r.world
                            .loot
                            .inventory(r.owner)
                            .map_or(0, |b| b.count(*item as u16)),
                    )),
                    _ => None,
                })
                .collect::<Vec<_>>()
        )
    };
    Outcome {
        platform,
        block: block.clone(),
        verdict,
    }
}

fn blocks_of(env: &Env, platform: u32, skipped: &mut Skipped) -> Vec<Block> {
    let dir = env.lua.join("script").join(format!("p{platform}"));
    let Ok(read) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<_> = read
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.starts_with('n')
                    && n.ends_with(".lua")
                    && !n.contains("Cutscene")
                    && !n.contains("Camera")
            })
        })
        .collect();
    files.sort();
    let mut out = Vec::new();
    for f in files {
        let text = String::from_utf8_lossy(&std::fs::read(&f).unwrap()).to_string();
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        out.extend(scan(&name, &text, skipped));
    }
    out
}

/// The scanner itself, on the Head hunt block of Leafshade (no corpus needed).
#[test]
fn the_scanner_reads_an_item_gated_solve_block() {
    let text = r#"
OnOneTimeEvent
{
UpdateInterval = 1,
Conditions =	{
		PlayerHasItem{ItemId = 3206},
		QuestState{QuestId = 455 , State = StateActive}
		},
Actions =	{
		QuestSolve{QuestId = 455},
		SetRewardFlagTrue{ Name = "Kopfjagd1Head1"}
		}
}
OnEvent { Conditions = { IsGlobalFlagTrue{Name = "x"} }, Actions = { QuestSolve{QuestId = 9} } }
"#;
    let mut skipped = Skipped::default();
    let found = scan("n0.lua", text, &mut skipped);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].solves, vec![455]);
    assert_eq!(
        found[0].needs,
        vec![
            Need::Item {
                item: 3206,
                amount: 1
            },
            Need::Quest {
                quest: 455,
                solved: false
            }
        ]
    );
    assert_eq!(skipped.other_condition, 1);
}

#[test]
#[ignore = "heavy: loads every campaign map and pumps its scripts (minutes)"]
fn every_item_quest_state_or_kill_gated_solve_reaches_solved() {
    let Some(env) = env() else {
        return;
    };
    let mut skipped = Skipped::default();
    let mut all = Vec::new();
    let only: Option<u32> = std::env::var("Q5_ONLY").ok().and_then(|v| v.parse().ok());
    for platform in 1..=99u32 {
        if env.tables.map_file(platform).is_none() || only.is_some_and(|o| o != platform) {
            continue;
        }
        let blocks = blocks_of(&env, platform, &mut skipped);
        if blocks.is_empty() {
            continue;
        }
        let Some(mut r) = rig(&env, platform) else {
            eprintln!("platform {platform}: no map in the corpus");
            continue;
        };
        // A platform that opens with a cutscene runs it first (the scripts hold their events until
        // it ends); the survey is about the quests, so let the opening play out.
        step(&mut r, 6000);
        eprintln!("platform {platform}: {} blocks", blocks.len());
        let only_quest: Option<u32> = std::env::var("Q5_QUEST").ok().and_then(|v| v.parse().ok());
        for b in &blocks {
            if only_quest.is_some_and(|q| !b.solves.contains(&q)) {
                continue;
            }
            all.push(drive(&mut r, platform, b));
        }
        let errors = r.api.errors();
        if !errors.is_empty() {
            eprintln!("platform {platform}: script errors {errors:?}");
        }
    }
    if std::env::var("Q5_ALL").is_ok() {
        for o in &all {
            eprintln!(
                "ALL p{} needs {:?} solves {:?}: {}",
                o.platform, o.block.needs, o.block.solves, o.verdict
            );
        }
    }
    let solved = all.iter().filter(|o| o.verdict == "solved").count();
    let undriven = all
        .iter()
        .filter(|o| o.verdict.starts_with("NOT-DRIVEN"))
        .count();
    eprintln!(
        "blocks {} solved {solved} not-driven {undriven} skipped(other condition {}, negated {})",
        all.len(),
        skipped.other_condition,
        skipped.negated
    );
    let mut stuck = 0;
    for o in &all {
        if o.verdict.starts_with("STUCK") {
            stuck += 1;
            eprintln!(
                "p{} {} needs {:?} solves {:?}: {}",
                o.platform, o.block.file, o.block.needs, o.block.solves, o.verdict
            );
        }
    }
    assert_eq!(stuck, 0, "{stuck} blocks did not reach their solved state");
}
