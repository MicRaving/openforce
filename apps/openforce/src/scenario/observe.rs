// SPDX-License-Identifier: GPL-3.0-or-later
//! The observation keys of a live playtest (PLAYTEST-006): what a person at the window knows and
//! the scenario snapshot did not say. Each key is read-only data the game already holds; none is
//! built unless a path asks for it (the big root tree is rebuilt for every read, `probe::read_in`).
//!
//! | path | what |
//! |---|---|
//! | `quests.book` | every quest the book lists: id, parent, title, the long text as the page shows it, state, solved count, which tab lists it |
//! | `quests.log` | the quest changes the UI saw (tick, quest, from, to) |
//! | `dialog.history` | the last 50 dialog lines (speaker, tag, text, tick, length) |
//! | `notices` | the last 20 HUD notices (tick, text) |
//! | `ui.windows` | which windows are open |
//! | `inventory`, `equipment` | the avatar's backpack and worn items, and the heroes' worn items, with names |
//! | `spells.known` | the spell book's items (what the player learned, page 9) |
//! | `spells.memory` | the avatar's spell bar (the memorised memory, slot by slot) |
//! | `rts.buildings`, `rts.units`, `rts.monuments_owned` | the player's economy: buildings with their state, units, every monument with its owner |
//! | `figures.near[.N]` | the figures within N cells (12) of the avatar: id, owner, life, job, hostile |
//! | `script.fired` | the last 50 transitions the scripts fired |
//! | `script.waits` | what the scripts wait for (the planner's candidates: machine, transition, goal, weight) |
//! | `script.gates[.MACHINE]` | every machine's current state with each transition's conditions as last read |

use crate::play::Game;
use crate::shell::Shell;
use serde_json::{json, Map, Value};
use sf_game::Cell;
use std::collections::VecDeque;
use std::sync::Mutex;

/// How many notices the log keeps.
const NOTICES: usize = 20;
/// How many dialog lines `dialog.history` returns.
const DIALOG_LINES: usize = 50;
/// How many fired transitions `script.fired` returns.
const FIRED: usize = 50;
/// The default radius of `figures.near`, in cells, and its ceiling.
const NEAR_DEFAULT: u16 = 12;
const NEAR_MAX: u16 = 80;
/// The most rows a list key returns.
const ROWS: usize = 500;

/// The HUD notices shown so far, newest last, with the tick each appeared on.
#[cfg(not(test))]
static NOTICE_LOG: Mutex<VecDeque<(u64, String)>> = Mutex::new(VecDeque::new());

// In the tests the log is **per thread**: every test runs on its own thread, and a shared log let
// one test's notices (or its `forget_notices`) change what another test's `notices` probe read.
#[cfg(test)]
thread_local! {
    static NOTICE_LOG: std::cell::RefCell<VecDeque<(u64, String)>> =
        const { std::cell::RefCell::new(VecDeque::new()) };
}

fn with_log<T>(f: impl FnOnce(&mut VecDeque<(u64, String)>) -> T) -> Option<T> {
    #[cfg(not(test))]
    {
        NOTICE_LOG.lock().ok().map(|mut log| f(&mut log))
    }
    #[cfg(test)]
    {
        Some(NOTICE_LOG.with(|log| f(&mut log.borrow_mut())))
    }
}

/// A notice went up (`GameUi::set_notice`): remember it for `notices`.
pub fn note_notice(text: &str) {
    let tick = crate::ledger::tick();
    with_log(|log| {
        if log.len() >= NOTICES {
            log.pop_front();
        }
        log.push_back((tick, text.to_string()));
    });
}

/// A new campaign starts (the prologue's hand-over): the notices of the game that ended are not
/// the new hero's history. The log is a process-wide diagnostic, so nothing else clears it (X1).
pub fn forget_notices() {
    with_log(VecDeque::clear);
}

/// How many notices the log holds (a test convenience).
#[cfg(test)]
pub(crate) fn notice_count() -> usize {
    with_log(|log| log.len()).unwrap_or(0)
}

fn notices() -> Value {
    with_log(|log| {
        Value::Array(
            log.iter()
                .map(|(tick, text)| json!({"tick": tick, "text": text}))
                .collect(),
        )
    })
    .unwrap_or(Value::Null)
}

/// The value of an observation path and how many leading path segments it used, or `None` when
/// the path is not an observation key (the caller reads the root tree then).
pub fn key(shell: &Shell, path: &str, viewport: (u32, u32)) -> Option<(Value, usize)> {
    let mut seg = path.split('.');
    let first = seg.next()?;
    let second = seg.next();
    let third = seg.next();
    let game = shell.game();
    let found = match (first, second) {
        ("notices", _) => return Some((notices(), 1)),
        ("quests", Some("book")) => (game.map_or(Value::Null, quests_book), 2),
        ("quests", Some("log")) => (game.map_or(Value::Null, quests_log), 2),
        ("dialog", Some("history")) => (game.map_or(Value::Null, dialog_history), 2),
        ("ui", Some("windows")) => (windows(shell), 2),
        ("inventory", _) => return Some((game.map_or(Value::Null, inventory), 1)),
        ("equipment", _) => return Some((game.map_or(Value::Null, equipment), 1)),
        // The spell book (page 9, SPELL-01-25): what the player has learned. The spell bar
        // (`hero_spells`) is the memorised memory and stays empty until a spell is put on a
        // memory slot - reading it as "known" made the playtest's learned War Cry and Healing
        // look lost while the book held both (pt-bow3 Y5a).
        ("spells", Some("known")) => (
            game.map_or(Value::Null, |g| {
                json!(g.world_ref().known_spell_items(sf_game::avatar::HERO_OWNER))
            }),
            2,
        ),
        ("spells", Some("memory")) => (game.map_or(Value::Null, |g| json!(g.hero_spells())), 2),
        ("rts", Some("buildings")) => (game.map_or(Value::Null, rts_buildings), 2),
        ("rts", Some("units")) => (game.map_or(Value::Null, rts_units), 2),
        ("rts", Some("monuments_owned")) => (game.map_or(Value::Null, rts_monuments), 2),
        // The figures the last frame's scene holds, as it draws them (xray25): where each stands
        // on the window, its job and building, its fade and its flat shade's side.
        ("figures", Some("drawn")) => (
            game.map_or(Value::Null, |g| Value::Array(g.drawn_figures(viewport))),
            2,
        ),
        ("figures", Some("near")) => {
            let radius = third
                .and_then(|n| n.parse::<u16>().ok())
                .map_or(NEAR_DEFAULT, |n| n.min(NEAR_MAX));
            let used = if third.is_some_and(|n| n.parse::<u16>().is_ok()) {
                3
            } else {
                2
            };
            (game.map_or(Value::Null, |g| figures_near(g, radius)), used)
        }
        ("script", Some("fired")) => (game.map_or(Value::Null, script_fired), 2),
        ("script", Some("waits")) => (game.map_or(Value::Null, script_waits), 2),
        ("script", Some("gates")) => {
            let (value, used) = match third {
                Some(machine) => (
                    game.map_or(Value::Null, |g| script_gates(g, Some(machine))),
                    3,
                ),
                None => (game.map_or(Value::Null, |g| script_gates(g, None)), 2),
            };
            (value, used)
        }
        _ => return None,
    };
    Some(found)
}

/// The cheap observation keys, for the whole-tree `snapshot` (the two heavy ones, `script.waits`
/// and `script.gates`, are read by path).
pub fn light(shell: &Shell) -> Map<String, Value> {
    let game = shell.game();
    let mut out = Map::new();
    out.insert("notices".into(), notices());
    out.insert(
        "quests".into(),
        json!({"book": game.map_or(Value::Null, quests_book),
               "log": game.map_or(Value::Null, quests_log)}),
    );
    out.insert(
        "dialog".into(),
        json!({"history": game.map_or(Value::Null, dialog_history)}),
    );
    out.insert("windows".into(), windows(shell));
    out.insert("inventory".into(), game.map_or(Value::Null, inventory));
    out.insert("equipment".into(), game.map_or(Value::Null, equipment));
    out.insert(
        "figures_near".into(),
        game.map_or(Value::Null, |g| figures_near(g, NEAR_DEFAULT)),
    );
    out.insert(
        "script_fired".into(),
        game.map_or(Value::Null, script_fired),
    );
    out
}

fn quests_book(game: &Game) -> Value {
    let Some(ui) = game.ui() else {
        return Value::Null;
    };
    let book = ui.questbook();
    let mut rows: Vec<_> = book
        .quests
        .values()
        .filter(|e| e.state != 0 || e.solved != 0)
        .collect();
    rows.sort_by_key(|e| (e.order, e.id));
    Value::Array(
        rows.into_iter()
            .map(|e| {
                json!({
                    "id": e.id, "parent": e.parent, "main": e.main, "title": e.title,
                    "text": e.text, "state": e.state, "solved": e.solved, "order": e.order,
                    "in_active_tab": book.listed(sf_ui::Tab::Active, e),
                    "in_solved_tab": book.listed(sf_ui::Tab::Solved, e),
                })
            })
            .collect(),
    )
}

fn quests_log(game: &Game) -> Value {
    let Some(ui) = game.ui() else {
        return Value::Null;
    };
    Value::Array(
        ui.quest_log()
            .iter()
            .map(|e| json!({"tick": e.tick, "quest": e.quest, "title": e.title, "from": e.from, "to": e.to}))
            .collect(),
    )
}

fn dialog_history(game: &Game) -> Value {
    let Some(ui) = game.ui() else {
        return Value::Null;
    };
    let lines = ui.shown_lines();
    let from = lines.len().saturating_sub(DIALOG_LINES);
    Value::Array(
        lines
            .get(from..)
            .unwrap_or(&[])
            .iter()
            .map(|l| {
                json!({"speaker": format!("{:?}", l.speaker), "tag": l.tag, "text": l.text,
                       "started": l.started, "length": l.length})
            })
            .collect(),
    )
}

fn windows(shell: &Shell) -> Value {
    let Some(game) = shell.game() else {
        return json!({"options": shell.options_window().is_some(),
                      "save_load": shell.save_load_window().is_some()});
    };
    let ui = game.ui();
    json!({
        "dialog": ui.is_some_and(|u| u.dialog_open()),
        "loot": ui.is_some_and(|u| u.loot_open()),
        "inventory": ui.is_some_and(|u| u.inventory_open()),
        // The inventory window's page (the quest book, the spells, the character...).
        "inventory_page": ui
            .filter(|u| u.inventory_open())
            .and_then(|u| u.quest_page())
            .map(|p| format!("{p:?}")),
        "trade": ui.is_some_and(|u| u.trade_open()),
        "travel": ui.is_some_and(|u| u.travel_open()),
        "game_menu": game.menu_open(),
        "options": shell.options_window().is_some(),
        "save_load": shell.save_load_window().is_some(),
        "any_window": ui.is_some_and(|u| u.any_window_open()),
    })
}

fn avatar_owner(game: &Game) -> Option<u16> {
    game.world_ref().figure(game.hero()).map(|f| f.owner)
}

fn item_row(game: &Game, item: u16) -> (u16, String) {
    let name = game.ui().map_or_else(String::new, |u| u.item_name(item));
    (item, name)
}

fn inventory(game: &Game) -> Value {
    let world = game.world_ref();
    let Some(owner) = avatar_owner(game) else {
        return Value::Null;
    };
    let entries: Vec<Value> = world
        .loot
        .inventory(owner)
        .map(|bag| {
            bag.entries
                .iter()
                .take(ROWS)
                .map(|e| {
                    let (item, name) = item_row(game, e.item);
                    json!({"item": item, "name": name, "count": e.count, "page": e.page, "slot": e.slot})
                })
                .collect()
        })
        .unwrap_or_default();
    json!({"copper": world.loot.copper(owner), "count": entries.len(), "items": entries})
}

fn worn(game: &Game, items: &[u16]) -> Value {
    Value::Array(
        items
            .iter()
            .enumerate()
            .filter(|(_, item)| **item != 0)
            .map(|(slot, item)| {
                let (item, name) = item_row(game, *item);
                json!({"slot": slot, "item": item, "name": name})
            })
            .collect(),
    )
}

fn equipment(game: &Game) -> Value {
    let world = game.world_ref();
    let Some(owner) = avatar_owner(game) else {
        return Value::Null;
    };
    let avatar = world
        .figure(game.hero())
        .map_or(Value::Null, |f| worn(game, &f.equipment));
    let heroes: Vec<Value> = world
        .heroes
        .equipment
        .iter()
        .filter(|((p, c), _)| *p == owner && *c != 0)
        .map(|((_, c), items)| json!({"character": c, "worn": worn(game, items)}))
        .collect();
    json!({"avatar": avatar, "heroes": heroes})
}

fn rts_buildings(game: &Game) -> Value {
    let world = game.world_ref();
    let player = avatar_owner(game).unwrap_or(1);
    Value::Array(
        world
            .rts
            .records
            .iter()
            .take(ROWS)
            .map(|(id, r)| {
                json!({
                    "id": id, "kind": r.kind, "cell": [r.cell.x, r.cell.y], "owner": r.owner,
                    "mine": r.owner == player, "race": r.race, "complete": r.is_complete(),
                    "progress": r.progress(), "health": r.health, "life_max": r.life_max,
                    "workers": r.workers, "max_workers": r.max_workers, "level": r.level,
                })
            })
            .collect(),
    )
}

fn rts_units(game: &Game) -> Value {
    let world = game.world_ref();
    let player = avatar_owner(game).unwrap_or(1);
    Value::Array(
        world
            .figures()
            .filter(|(_, f)| !f.is_free() && f.owner == player)
            .take(ROWS)
            .map(|(slot, f)| {
                json!({
                    "slot": slot, "unit": f.unit_id, "cell": [f.cell.x, f.cell.y],
                    "life": f.stats.life.current(), "life_max": f.stats.life.max(),
                    "job": f.job.id.0, "worker": world.is_worker(slot),
                    "role": world.worker_role(slot),
                    "dead": f.has_flag(sf_game::figure::figure_flags::DEAD),
                })
            })
            .collect(),
    )
}

fn rts_monuments(game: &Game) -> Value {
    let world = game.world_ref();
    Value::Array(
        world
            .rts
            .monuments
            .values()
            .map(|m| {
                json!({"object": m.object, "kind": m.kind, "cell": [m.cell.x, m.cell.y],
                       "owner": m.owner, "queue": m.queue.len()})
            })
            .collect(),
    )
}

fn figures_near(game: &Game, radius: u16) -> Value {
    let world = game.world_ref();
    let hero = game.hero();
    let Some(me) = world.figure(hero) else {
        return Value::Null;
    };
    let (at, player) = (me.cell, me.owner);
    let mut near: Vec<(u16, u16, &sf_game::Figure)> = world
        .figures()
        .filter(|(slot, f)| !f.is_free() && *slot != hero)
        .map(|(slot, f)| (cheb(at, f.cell), slot, f))
        .filter(|(d, _, _)| *d <= radius)
        .collect();
    near.sort_by_key(|(d, slot, _)| (*d, *slot));
    Value::Array(
        near.into_iter()
            .take(60)
            .map(|(distance, slot, f)| {
                let standing = world.standing_of(player, f);
                json!({
                    "slot": slot, "npc": f.npc_id, "unit": f.unit_id, "owner": f.owner,
                    "cell": [f.cell.x, f.cell.y], "distance": distance,
                    "life": f.stats.life.current(), "life_max": f.stats.life.max(),
                    "dead": f.has_flag(sf_game::figure::figure_flags::DEAD),
                    "job": f.job.id.0,
                    "standing": format!("{standing:?}"),
                    "hostile": matches!(standing, sf_game::battle::Standing::Hostile),
                })
            })
            .collect(),
    )
}

/// The distance in cells (the larger axis step).
fn cheb(a: Cell, b: Cell) -> u16 {
    a.x.abs_diff(b.x).max(a.y.abs_diff(b.y))
}

fn script_fired(game: &Game) -> Value {
    let Some(api) = game.script() else {
        return Value::Null;
    };
    let fired = api.fired();
    let from = fired.len().saturating_sub(FIRED);
    json!({
        "total": fired.len(),
        "last": fired
            .get(from..)
            .unwrap_or(&[])
            .iter()
            .map(|f| json!({"tick": f.tick, "npc": f.npc, "transition": f.transition, "to": f.to}))
            .collect::<Vec<_>>(),
    })
}

fn script_waits(game: &Game) -> Value {
    let Some(api) = game.script() else {
        return Value::Null;
    };
    let chests: Vec<sf_walk::plan::Chest> = game
        .ui()
        .map(|ui| {
            ui.chests()
                .iter()
                .map(|c| sf_walk::plan::Chest {
                    handle: c.handle,
                    object: c.object,
                    cell: c.cell,
                })
                .collect()
        })
        .unwrap_or_default();
    let model = api.model();
    let mut found = sf_walk::plan::candidates(&model, game.world_ref(), game.hero(), &chests);
    found.sort_by(|a, b| b.weight.cmp(&a.weight).then(a.machine.cmp(&b.machine)));
    Value::Array(
        found
            .iter()
            .take(ROWS)
            .map(|c| {
                json!({"machine": c.machine, "transition": c.transition, "goal": c.goal.describe(),
                       "weight": c.weight})
            })
            .collect(),
    )
}

/// Every machine's current state and its transitions' conditions as last read (`machine`: only
/// that one). Machines with no live transition are left out.
fn script_gates(game: &Game, machine: Option<&str>) -> Value {
    let Some(api) = game.script() else {
        return Value::Null;
    };
    let model = api.model();
    let mut out = Map::new();
    for m in &model.machines {
        if machine.is_some_and(|name| name != m.name) {
            continue;
        }
        let Some(state) = m.current.and_then(|s| model.states.get(s)) else {
            continue;
        };
        let transitions: Vec<Value> = state
            .transitions
            .iter()
            .filter_map(|t| model.transitions.get(*t))
            .map(|t| {
                let conditions: Vec<Value> = t
                    .conditions
                    .iter()
                    .filter_map(|c| model.nodes.get(*c))
                    .map(|n| {
                        json!({
                            "class": n.class, "negated": n.negated, "interval": n.interval,
                            "cache": n.cache, "stamp": n.stamp,
                            "args": n.args.iter().filter_map(|a| a.num()).collect::<Vec<f64>>(),
                        })
                    })
                    .collect();
                json!({
                    "name": t.name,
                    "to": model.states.get(t.target).map_or("?", |s| s.name.as_str()),
                    "removed": t.removed,
                    "conditions": conditions,
                })
            })
            .collect();
        if out.len() >= ROWS {
            break;
        }
        out.insert(
            m.name.clone(),
            json!({"state": state.name, "transitions": transitions}),
        );
    }
    Value::Object(out)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    /// The tests that read or empty the one process-wide notice log run one at a time.
    static LOG_TESTS: Mutex<()> = Mutex::new(());

    /// X1: the prologue's hand-over empties the log (base: two tutorial tips survived into the
    /// campaign's `notices`).
    #[test]
    fn a_new_campaign_starts_with_no_notices() {
        let _own = LOG_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        note_notice("Go west to the portal to leave the map");
        forget_notices();
        assert_eq!(notices().as_array().map(Vec::len), Some(0));
    }

    /// The notice log keeps the last twenty, oldest first, with the tick each came on.
    #[test]
    fn the_notice_log_keeps_the_last_twenty() {
        let _own = LOG_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        forget_notices();
        for i in 0..25 {
            note_notice(&format!("notice {i}"));
        }
        let v = notices();
        let list = v.as_array().unwrap();
        assert_eq!(list.len(), NOTICES);
        assert_eq!(list[0]["text"], "notice 5");
        assert_eq!(list[NOTICES - 1]["text"], "notice 24");
    }

    #[test]
    fn the_distance_is_the_larger_axis_step() {
        assert_eq!(cheb(Cell::new(10, 10), Cell::new(13, 18)), 8);
        assert_eq!(cheb(Cell::new(10, 10), Cell::new(10, 10)), 0);
    }
}
