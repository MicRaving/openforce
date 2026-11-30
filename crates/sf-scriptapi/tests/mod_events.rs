// SPDX-License-Identifier: GPL-3.0-or-later
//! The mod event bus on the game side (`docs/spec/EVENTS-01.md`): a mod script's `Events.On`
//! handlers run for the events the pump dispatches.
//!
//! Each test writes a temporary mod script (a loose file under the lane's `target/`, mounted as
//! the campaign overlay the loader already reads) that appends what it sees to a global, then
//! provokes the world moment and reads the global back. Skips when the install or the corpus map
//! is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::{Path, PathBuf};

use sf_game::figure::{figure_flags, Cell};
use sf_game::rts::construction::{building_flags, BuildingRecord};
use sf_game::spells::{SpellRow, SpellTarget};
use sf_game::{Figure, GridPlanner, World};
use sf_scriptapi::ScriptApi;

/// A scratch overlay holding one mod script, under the lane's target directory.
fn write_mod_script(tag: &str, body: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let root = target.join("script-r51").join("mod-events").join(tag);
    let script = root.join("script").join("mod_events.lua");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    std::fs::write(&script, body).unwrap();
    root
}

/// A host over `tag`'s mod script, with no per-npc machines loaded (the platform's own scripts
/// still run), and the Greyfell world it pumps.
fn host(install: &Path, tag: &str, body: &str) -> Option<(ScriptApi, World)> {
    let overlay = write_mod_script(tag, body);
    let grid = common::greyfell_grid(install)?;
    let mut world = World::new(grid, common::job_table(install));
    let mut api = ScriptApi::new_overlaid(install, Some(&overlay), 63).ok()?;
    api.set_event_scripts(vec!["script/mod_events.lua".to_string()]);
    api.load_with(&[], &[]);
    // The first pump records the baseline; nothing before it is an event.
    api.pump(&mut world);
    Some((api, world))
}

/// The `seen` global the mod scripts append to.
fn seen(api: &mut ScriptApi) -> String {
    api.eval("return seen")
        .ok()
        .and_then(|v| v.first().and_then(|v| v.to_bytes()))
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

/// A figure of owner 2 (not the avatar), standing at `cell`.
fn unit(cell: Cell) -> Figure {
    Figure {
        cell,
        destination: cell,
        owner: 2,
        unit_id: 100,
        race: 1,
        level: 1,
        ..Figure::default()
    }
}

fn step_and_pump(api: &mut ScriptApi, world: &mut World) {
    world.step(&mut GridPlanner);
    api.pump(world);
}

const FIGURE_SCRIPT: &str = r#"
seen = ""
Events.On("figure.damage", function(e)
  seen = seen .. "damage " .. e.figure .. " " .. e.amount .. " " .. e.life .. ";"
end)
Events.On("figure.death", function(e)
  seen = seen .. "death " .. e.figure .. " " .. e.unit .. ";"
end)
"#;

#[test]
fn figure_damage_and_death_reach_a_mod_handler() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = host(&install, "figure", FIGURE_SCRIPT) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    let cell = Cell { x: 40, y: 40 };
    world.insert(900, unit(cell));
    step_and_pump(&mut api, &mut world);
    assert_eq!(seen(&mut api), "", "a placed figure is no event");

    // 10 points of the life word used: figure.damage carries the amount and the life left.
    let mut hurt = unit(cell);
    hurt.stats.life.base = 100;
    hurt.stats.life.used = 10;
    world.insert(900, hurt);
    step_and_pump(&mut api, &mut world);
    assert_eq!(
        seen(&mut api),
        "damage 900 10 90;",
        "figure.damage: figure, amount, life"
    );

    // The blow that kills: the DEAD flag comes on, the death follows the damage.
    let mut dead = unit(cell);
    dead.stats.life.base = 100;
    dead.stats.life.used = 100;
    dead.flags |= figure_flags::DEAD;
    world.insert(900, dead);
    step_and_pump(&mut api, &mut world);
    let text = seen(&mut api);
    assert!(text.starts_with("damage 900 10 90;"), "{text}");
    assert!(text.contains("damage 900 90 0;"), "{text}");
    assert!(text.contains("death 900 100;"), "{text}");
}

const STEP_SCRIPT: &str = r#"
seen = ""
Events.On("figure.enter_cell", function(e)
  seen = seen .. "step " .. e.figure .. " " .. e.from.x .. "," .. e.from.y ..
           ">" .. e.to.x .. "," .. e.to.y .. ";"
end, { figure = 901 })
"#;

#[test]
fn a_step_raises_enter_cell_and_the_figure_filter_limits_it() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = host(&install, "step", STEP_SCRIPT) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    world.insert(900, unit(Cell { x: 40, y: 40 }));
    world.insert(901, unit(Cell { x: 50, y: 50 }));
    step_and_pump(&mut api, &mut world);

    // Both figures step; the filter names 901, so only its event reaches the handler.
    world.insert(900, unit(Cell { x: 41, y: 40 }));
    world.insert(901, unit(Cell { x: 50, y: 51 }));
    step_and_pump(&mut api, &mut world);
    assert_eq!(seen(&mut api), "step 901 50,50>50,51;");
}

const SPELL_SCRIPT: &str = r#"
seen = ""
Events.On("spell.add", function(e)
  seen = seen .. "add " .. e.slot .. " " .. e.spell .. " " .. e.line .. ";"
end)
Events.On("spell.resolve", function(e)
  seen = seen .. "resolve " .. e.slot .. " " .. e.run .. ";"
end)
Events.On("spell.tick", function(e)
  seen = seen .. "tick " .. e.slot .. " " .. e.run .. ";"
end)
Events.On("spell.end", function(e)
  seen = seen .. "end " .. e.slot .. ";"
end)
"#;

#[test]
fn spell_add_resolve_tick_and_end_reach_a_mod_handler() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = host(&install, "spell", SPELL_SCRIPT) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    world.insert(900, unit(Cell { x: 40, y: 40 }));
    world.insert(901, unit(Cell { x: 41, y: 40 }));
    step_and_pump(&mut api, &mut world);

    // Pain (spell 14, line 18) on 901, from 900. Added without a step, so the slot survives the
    // pump: `spell.add` carries the slot, its spell and line.
    let spell = SpellRow::pain().id;
    let slot = world
        .add_spell(spell, SpellTarget::figure(900), SpellTarget::figure(901))
        .expect("a slot for Pain");
    api.pump(&mut world);
    assert_eq!(
        seen(&mut api),
        format!("add {slot} 14 18;"),
        "spell.add: the new slot, its spell and line"
    );
    // The tick that runs it: the resolve record, then the slot's end.
    step_and_pump(&mut api, &mut world);
    let text = seen(&mut api);
    assert_eq!(
        text,
        format!("add {slot} 14 18;resolve {slot} 1;end {slot};"),
        "spell.resolve carries the first run, spell.end the slot that left the table"
    );
    // A later run of a lasting slot is a tick, never a second resolve (EVENTS-01 §1).
    for _ in 0..4 {
        step_and_pump(&mut api, &mut world);
    }
    let text = seen(&mut api);
    assert!(
        !text.contains(&format!("resolve {slot} 2;")),
        "a later run is no resolve: {text}"
    );
}

const ITEM_SCRIPT: &str = r#"
seen = ""
Events.On("item.equip", function(e)
  seen = seen .. "equip " .. e.slot .. " " .. e.item .. ";"
end)
Events.On("item.unequip", function(e)
  seen = seen .. "unequip " .. e.slot .. " " .. e.item .. ";"
end)
"#;

#[test]
fn equipment_changes_raise_equip_and_unequip() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = host(&install, "item", ITEM_SCRIPT) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    let cell = Cell { x: 40, y: 40 };
    world.insert(900, unit(cell));
    step_and_pump(&mut api, &mut world);

    let mut worn = unit(cell);
    worn.equipment[4] = 1234;
    world.insert(900, worn);
    step_and_pump(&mut api, &mut world);
    assert_eq!(seen(&mut api), "equip 4 1234;", "item.equip: slot and item");

    world.insert(900, unit(cell));
    step_and_pump(&mut api, &mut world);
    assert_eq!(
        seen(&mut api),
        "equip 4 1234;unequip 4 1234;",
        "item.unequip: the slot and the item that left it"
    );
}

const LEVEL_SCRIPT: &str = r#"
seen = ""
Events.On("figure.level_up", function(e)
  seen = seen .. "level " .. e.previous_level .. ">" .. e.level .. ";"
end)
"#;

#[test]
fn the_avatars_level_up_reaches_a_mod_handler() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = host(&install, "level", LEVEL_SCRIPT) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    let cell = Cell { x: 40, y: 40 };
    let avatar = Figure {
        cell,
        destination: cell,
        owner: sf_game::avatar::HERO_OWNER,
        unit_id: 0,
        race: 0,
        level: 3,
        ..Figure::default()
    };
    world.insert(900, avatar);
    step_and_pump(&mut api, &mut world);
    assert_eq!(world.avatar(), Some(900), "the fixture is the avatar");
    assert_eq!(seen(&mut api), "");

    let mut levelled = world.figure(900).cloned().unwrap();
    levelled.level = 4;
    world.insert(900, levelled);
    step_and_pump(&mut api, &mut world);
    assert_eq!(seen(&mut api), "level 3>4;");
}

const BUILDING_SCRIPT: &str = r#"
seen = ""
Events.On("building.done", function(e)
  seen = seen .. "done " .. e.building .. " " .. e.what .. ";"
end)
Events.On("building.hit", function(e)
  seen = seen .. "hit " .. e.building .. " " .. e.damage .. ";"
end)
Events.On("building.destroyed", function(e)
  seen = seen .. "destroyed " .. e.building .. ";"
end)
"#;

#[test]
fn building_events_reach_a_mod_handler() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = host(&install, "building", BUILDING_SCRIPT) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    let mut record = BuildingRecord {
        cell: Cell { x: 60, y: 60 },
        owner: 1,
        kind: 7,
        health: 100,
        life_max: 100,
        ..BuildingRecord::default()
    };
    world.rts.records.insert(3, record.clone());
    step_and_pump(&mut api, &mut world);

    // The last construction stroke: the record takes the COMPLETE flag.
    record.flags |= building_flags::COMPLETE;
    world.rts.records.insert(3, record.clone());
    step_and_pump(&mut api, &mut world);
    assert_eq!(seen(&mut api), "done 3 construction;");

    record.health = 70;
    world.rts.records.insert(3, record);
    step_and_pump(&mut api, &mut world);
    assert_eq!(seen(&mut api), "done 3 construction;hit 3 30;");

    world.rts.records.remove(&3);
    step_and_pump(&mut api, &mut world);
    assert_eq!(seen(&mut api), "done 3 construction;hit 3 30;destroyed 3;");
}

const SURFACE_SCRIPT: &str = r#"
seen = ""
local first = Events.On("figure.damage", function(e)
  seen = seen .. "damage;"
end)
Events.Off(first)
Events.On("figure.death", function(e)
  seen = seen .. "death;"
end)
"#;

#[test]
fn registration_errors_name_the_id_and_the_phase() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = host(&install, "surface", SURFACE_SCRIPT) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    // The surface: the five `Events` names, the register list and the mod's own tick.
    assert!(api.eval("return type(Events.On)").is_ok());
    assert!(api.eval("return type(Events.State)").is_ok());
    let tick = api.eval("return Events.Tick()").unwrap();
    assert_eq!(
        tick.first().and_then(|v| v.as_number()),
        Some(world.tick as f64)
    );
    let draw = |api: &mut ScriptApi, n: u16| {
        api.eval(&format!("return Events.Random({n})"))
            .ok()
            .and_then(|v| v.first().and_then(|v| v.as_number()))
            .unwrap()
    };
    let a = draw(&mut api, 100);
    assert!((0.0..=100.0).contains(&a));
    assert_eq!(a.fract(), 0.0);

    // An unknown id, an after-only id asked for a before handler, a misspelt phase, and an
    // unfiltered enter_cell are errors (round 52: every id dispatches, nine have a before phase).
    let unknown = api.eval("Events.On('figure.nope', function() end)");
    let message = unknown.unwrap_err();
    assert!(
        message.contains("unknown event id `figure.nope`"),
        "{message}"
    );
    let before = api
        .eval("Events.On('spell.add', function() end, { phase = 'before' })")
        .unwrap_err();
    assert!(before.contains("has no before phase"), "{before}");
    let mistyped = api
        .eval("Events.On('figure.damage', function() end, { phase = 'befor' })")
        .unwrap_err();
    assert!(mistyped.contains("takes phase"), "{mistyped}");
    let unfiltered = api
        .eval("Events.On('figure.enter_cell', function() end)")
        .unwrap_err();
    assert!(unfiltered.contains("needs a filter"), "{unfiltered}");
    // `figure.attack` dispatches since round 52, and its before phase is real.
    assert!(api
        .eval("Events.On('figure.attack', function() end)")
        .is_ok());
    assert!(api
        .eval("Events.On('figure.attack', function() end, { phase = 'before' })")
        .is_ok());

    // `Events.Off` took the damage handler off in the script; a death still arrives.
    world.insert(900, unit(Cell { x: 40, y: 40 }));
    step_and_pump(&mut api, &mut world);
    let mut dead = unit(Cell { x: 40, y: 40 });
    dead.flags |= figure_flags::DEAD;
    world.insert(900, dead);
    step_and_pump(&mut api, &mut world);
    assert_eq!(seen(&mut api), "death;");
}

const THROWING_SCRIPT: &str = r#"
seen = ""
Events.On("figure.death", function(e)
  seen = seen .. "x"
  error("mod handler failed")
end)
"#;

#[test]
fn a_handler_that_throws_is_logged_and_switched_off_after_three_errors() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = host(&install, "throwing", THROWING_SCRIPT) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    for round in 0..4 {
        let mut dead = unit(Cell { x: 40, y: 40 });
        dead.flags |= figure_flags::DEAD;
        world.insert(900 + round, dead);
        step_and_pump(&mut api, &mut world);
    }
    let death = sf_scriptapi::events::EventId::of("figure.death").unwrap();
    let handlers = api.events().handlers_of(death);
    assert_eq!(handlers.len(), 1);
    assert_eq!(handlers[0].1, 3, "three errors were counted");
    assert!(handlers[0].2, "the fourth death did not call it again");
    assert_eq!(seen(&mut api), "xxx", "the handler ran three times");
    assert!(
        api.log().iter().any(|l| l.contains("Events figure.death")),
        "the error is in the log: {:?}",
        api.log()
    );
}

const NOOP_SCRIPT: &str = r#"
seen = ""
local ids = { "spell.add", "spell.resolve", "spell.end", "figure.damage", "figure.death",
              "building.done", "building.hit", "building.destroyed", "spell.tick",
              "item.equip", "item.unequip", "figure.level_up" }
foreachi(ids, function(i, id)
  Events.On(id, function(e) end, { figure = 900 })
end)
Events.On("figure.enter_cell", function(e) end, { figure = 900 })
"#;

/// `EVENTS-01` §4.10 item 2: a handler on every id that does nothing changes nothing. The two
/// runs are built alike and stepped alike; the figure table and the fired transitions must agree.
#[test]
fn a_no_op_handler_on_every_id_changes_nothing() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let bare = host(&install, "bare", "seen = \"\"\n");
    let loaded = host(&install, "noop", NOOP_SCRIPT);
    let (Some((mut bare_api, mut bare_world)), Some((mut api, mut world))) = (bare, loaded) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    assert_eq!(
        api.events().len(),
        13,
        "a handler on every dispatched id: {:?}",
        api.errors()
    );
    for (index, host_world) in [&mut bare_world, &mut world].into_iter().enumerate() {
        host_world.insert(900, unit(Cell { x: 40, y: 40 }));
        host_world.insert(901, unit(Cell { x: 41, y: 40 }));
        let mut record = BuildingRecord {
            cell: Cell { x: 60, y: 60 },
            owner: 1,
            kind: 7,
            health: 100,
            life_max: 100,
            flags: building_flags::COMPLETE,
            ..BuildingRecord::default()
        };
        host_world.rts.records.insert(3, record.clone());
        if index == 1 {
            record.health = 40;
            host_world.rts.records.insert(3, record);
        }
    }
    for tick in 0..30 {
        for (api, world) in [(&mut bare_api, &mut bare_world), (&mut api, &mut world)] {
            if tick == 5 {
                let mut hurt = unit(Cell { x: 41, y: 40 });
                hurt.stats.life.base = 100;
                hurt.stats.life.used = 25;
                world.insert(901, hurt);
                world.add_spell(
                    SpellRow::pain().id,
                    SpellTarget::figure(900),
                    SpellTarget::figure(901),
                );
            }
            if tick == 9 {
                world.rts.records.remove(&3);
            }
            step_and_pump(api, world);
        }
    }
    let table = |world: &World| -> Vec<Option<Figure>> {
        (1..sf_game::spawn::FIGURE_SLOTS)
            .map(|i| world.figure(i).cloned())
            .collect()
    };
    assert_eq!(
        table(&bare_world),
        table(&world),
        "the figure table is unchanged by a no-op handler"
    );
    assert_eq!(
        bare_world.rts.records.keys().collect::<Vec<_>>(),
        world.rts.records.keys().collect::<Vec<_>>()
    );
    assert_eq!(
        bare_api.fired().len(),
        api.fired().len(),
        "the machines fired alike"
    );
}

const SIM_SCRIPT: &str = r#"
seen = ""
Events.On("figure.dying", function(e)
  seen = seen .. "dying " .. e.figure .. " " .. e.killer ..
          " " .. e.amount .. " " .. e.blow .. ";"
  if e.killer == 9 then return { survive = 1 } end
end, { phase = "before" })
Events.On("figure.dying", function(e)
  seen = seen .. "died " .. e.figure .. " " .. tostring(e.survived) .. ";"
end)
Events.On("figure.stealth", function(e)
  seen = seen .. "stealth " .. e.figure .. " " .. e.spell .. " " ..
           tostring(e.hidden) .. ";"
end)
Events.On("spell.refresh", function(e)
  seen = seen .. "refresh " .. e.slot .. " " .. e.verdict .. " " ..
           getn(e.older) .. ";"
end)
"#;

/// The thirteen ids that ride on the sim's own stages (`sf_game::script_events`): the after
/// records reach a mod handler, and a `before` handler runs inside the tick and changes the
/// action (`EVENTS-01` §4.10 items 3-4).
#[test]
fn the_sim_side_events_reach_a_mod_handler() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = host(&install, "sim", SIM_SCRIPT) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    // Invisibility (line 0x56) gives a stealth record on the add and one on the end.
    world.handlers.spells.insert_row(SpellRow {
        id: 60,
        line: 0x56,
        ..SpellRow::default()
    });
    let cell = Cell { x: 40, y: 40 };
    let mut hero = unit(cell);
    hero.owner = 1;
    hero.stats.life.base = 100;
    hero.stats.life.used = 99;
    world.insert(900, hero);
    let slot = world
        .add_spell(60, SpellTarget::figure(900), SpellTarget::figure(900))
        .expect("the spell was added");
    world.spell_done(slot);
    step_and_pump(&mut api, &mut world);
    let text = seen(&mut api);
    assert!(
        text.contains("stealth 900 60 true;"),
        "{text:?} {:?} {:?}",
        world.handlers.script.watched(),
        api.errors()
    );
    assert!(text.contains("stealth 900 60 false;"), "{text}");

    // The before handler on `figure.dying` is live from the second pump on: the fatal blow is
    // undone and the after handler sees `survived`.
    world.deal_damage(9, 900, 100);
    let hero = world.figure(900).cloned().expect("still there");
    assert!(
        !hero.has_flag(figure_flags::DEAD),
        "the before handler kept the figure alive"
    );
    step_and_pump(&mut api, &mut world);
    let text = seen(&mut api);
    assert!(text.contains("dying 900 9 100 melee;"), "{text}");
    assert!(text.contains("died 900 true;"), "{text}");
}

/// A before-only registration is enough: no after handler, no record, and the handler still runs.
#[test]
fn a_before_only_handler_runs_without_an_after_record() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let script = r#"
seen = ""
Events.On("figure.dying", function(e)
  seen = seen .. "dying " .. e.figure .. ";"
  return { survive = 1 }
end, { phase = "before" })
"#;
    let Some((mut api, mut world)) = host(&install, "beforeonly", script) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    let mut hero = unit(Cell { x: 40, y: 40 });
    hero.stats.life.base = 100;
    hero.stats.life.used = 99;
    world.insert(900, hero);
    step_and_pump(&mut api, &mut world);
    world.deal_damage(9, 900, 100);
    let hero = world.figure(900).cloned().expect("still there");
    assert!(!hero.has_flag(figure_flags::DEAD), "kept alive");
    assert_eq!(seen(&mut api), "dying 900;");
    step_and_pump(&mut api, &mut world);
    assert_eq!(
        seen(&mut api),
        "dying 900;",
        "no record for a before-only id"
    );
}

const STATE_SCRIPT: &str = r#"
seen = ""
Events.State.kills = 3
Events.State.camp = { name = "north", ids = { 5, 6, 7 }, open = 1 }
Events.On("figure.death", function(e)
  seen = seen .. "x"
  error("mod handler failed")
end)
"#;

/// `EVENTS-01` §4.6 and chunk `0xF043`: the mod's `Events.State` and its handlers' error counts
/// come back after a reload, and a reload with no mod state writes nothing.
#[test]
fn the_mod_state_round_trips_through_chunk_f043() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let (Some((mut api, mut world)), Some((mut again, mut world2))) = (
        host(&install, "state", STATE_SCRIPT),
        host(&install, "state2", STATE_SCRIPT),
    ) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    for round in 0..2 {
        let mut dead = unit(Cell { x: 40, y: 40 });
        dead.flags |= figure_flags::DEAD;
        world.insert(900 + round, dead);
        step_and_pump(&mut api, &mut world);
    }
    let bytes = api
        .export_mod_state()
        .expect("the state is plain data")
        .expect("there is state to keep");
    // A fresh host registers the same handlers, then takes the chunk.
    again.eval("Events.State.kills = 99").ok();
    again.import_mod_state(&bytes).expect("the chunk loads");
    let text = again
        .eval("return Events.State.camp.ids[3] .. Events.State.camp.name .. Events.State.kills")
        .ok()
        .and_then(|v| v.first().and_then(|v| v.to_bytes()))
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    assert_eq!(text, "7north3", "the table comes back whole");
    // Two more deaths: the restored error count (2) makes the third error switch it off.
    for round in 0..2 {
        let mut dead = unit(Cell { x: 40, y: 40 });
        dead.flags |= figure_flags::DEAD;
        world2.insert(900 + round, dead);
        step_and_pump(&mut again, &mut world2);
    }
    let death = sf_scriptapi::events::EventId::of("figure.death").unwrap();
    let handlers = again.events().handlers_of(death);
    assert_eq!(handlers[0].1, 3, "the count continued from the save");
    assert!(handlers[0].2);
    let chunk_id = sf_scriptapi::persist::MOD_STATE_CHUNK;
    assert_eq!(chunk_id, 0xF043);
    // A damaged chunk is refused by name.
    assert!(again.import_mod_state(&bytes[..bytes.len() / 2]).is_err());
    assert!(again.import_mod_state(&[9]).is_err());
    // No state and no trouble: nothing to write.
    let quiet = host(&install, "quiet", "seen = \"\"\n");
    if let Some((quiet_api, _)) = quiet {
        assert!(quiet_api.export_mod_state().unwrap().is_none());
    }
}

/// `survive = {life = n}` restores the figure to n life (clamped to 1..=max); a second death of the
/// same figure in the same tick is not asked again and runs the cascade (EVENTS-01 4.10 item 5).
#[test]
fn survive_with_a_life_restores_that_life_once_per_tick() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let script = r#"
seen = ""
Events.On("figure.dying", function(e)
  seen = seen .. "dying " .. e.figure .. ";"
  return { survive = { life = 40 } }
end, { phase = "before" })
"#;
    let Some((mut api, mut world)) = host(&install, "surviveLife", script) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    let mut hero = unit(Cell { x: 40, y: 40 });
    hero.stats.life.base = 100;
    hero.stats.life.used = 99;
    world.insert(900, hero);
    step_and_pump(&mut api, &mut world);
    world.deal_damage(9, 900, 100);
    let hero = world.figure(900).cloned().expect("still there");
    assert!(!hero.has_flag(figure_flags::DEAD), "kept alive");
    assert_eq!(
        hero.stats.life.max() - hero.stats.life.used,
        40,
        "restored to the life the handler named"
    );
    world.deal_damage(9, 900, 100);
    assert_eq!(seen(&mut api), "dying 900;", "asked once this tick");
    let hero = world.figure(900).cloned().expect("still there");
    assert!(hero.has_flag(figure_flags::DEAD), "the second death runs");
}

const EMISSION_SCRIPT: &str = r#"
seen = ""
function note(tag) seen = seen .. tag .. ";" end
Events.On("figure.cast", function(e) note("B cast") return { windup_ticks = 7 } end, { phase = "before" })
Events.On("spell.refresh", function(e) note("B refresh") return { verdict = "stack" } end, { phase = "before" })
Events.On("figure.attack", function(e) note("B attack") return { hit = 0 } end, { phase = "before" })
Events.On("figure.melee_hit", function(e) note("B melee") return { damage = 2 } end, { phase = "before" })
Events.On("figure.ranged_hit", function(e) note("B ranged") return { cancel = 1 } end, { phase = "before" })
Events.On("figure.dying", function(e) note("B dying") return { survive = 1 } end, { phase = "before" })
Events.On("building.worker_enter", function(e) note("B enter") return { cancel = 1 } end, { phase = "before" })
Events.On("aura.apply", function(e) note("B apply") return { cancel = 1 } end, { phase = "before" })
Events.On("spell.dispel", function(e) note("B dispel") return { ends = 0 } end, { phase = "before" })
Events.On("figure.cast", function(e) note("A cast " .. e.caster) end)
Events.On("spell.refresh", function(e) note("A refresh " .. e.verdict) end)
Events.On("figure.stealth", function(e) note("A stealth " .. e.figure) end)
Events.On("figure.attack", function(e) note("A attack " .. e.attacker) end)
Events.On("figure.melee_hit", function(e) note("A melee " .. e.damage) end)
Events.On("figure.ranged_hit", function(e) note("A ranged " .. e.attacker) end)
Events.On("figure.dying", function(e) note("A dying " .. e.figure) end)
Events.On("building.worker_enter", function(e) note("A enter " .. e.building) end)
Events.On("building.worker_leave", function(e) note("A leave " .. e.building) end)
Events.On("building.removed", function(e) note("A removed " .. e.building) end)
Events.On("aura.apply", function(e) note("A apply " .. e.slot) end)
Events.On("aura.remove", function(e) note("A aura_remove " .. e.slot) end)
Events.On("spell.dispel", function(e) note("A dispel " .. e.slot) end)
"#;

/// Each of the 13 sim-side ids (the emission points of `sf_game::script_events`) reaches its Lua
/// handler end to end: the before handler's answer changes the engine value, and the after
/// handler gets the payload at the next pump (EVENTS-01 section 5).
#[test]
fn every_sim_side_id_reaches_its_lua_handler() {
    use sf_game::script_events::{BLOW_MELEE, RULE_REPLACE_LINE, VERDICT_REPLACE, VERDICT_STACK};
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = host(&install, "emission", EMISSION_SCRIPT) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    step_and_pump(&mut api, &mut world);
    step_and_pump(&mut api, &mut world);
    let s = &mut world.handlers.script;
    let cast = s.cast(1, 2, 0x10, sf_game::JobTarget::default(), 12);
    assert_eq!(cast.windup, Some(7));
    let older = [(3u16, 7u16, 0x34u16)];
    let verdict = s.refresh(4, 5, 0x34, 6, &older, VERDICT_REPLACE, RULE_REPLACE_LINE);
    assert_eq!(verdict, VERDICT_STACK);
    let attack = s.attack(9, 10, BLOW_MELEE, 80, 21, true);
    assert_eq!(attack.hit, Some(false));
    assert_eq!(s.melee_hit(9, 10, 15, false), 2);
    assert_eq!(s.ranged_hit(11, 12, 7), None, "deflected");
    assert!(s.dying(13, 9, 100, sf_game::spells::Blow::Melee));
    assert!(s.worker_enter(20, 21, 2), "refused");
    assert!(s.aura_apply(30, 31, 0x57, 32, 33, 1), "cancelled");
    assert!(!s.dispel(34, 31, 0x57, 33, true, true), "ends = 0");
    s.stealth(40, 60, true);
    s.worker_leave(20, 21, 2);
    s.building_removed(22, 2, 5);
    s.aura_remove(35, 31, 0x57, 32, 33);
    api.pump(&mut world);
    let text = seen(&mut api);
    for tag in [
        "B cast",
        "B refresh",
        "B attack",
        "B melee",
        "B ranged",
        "B dying",
        "B enter",
        "B apply",
        "B dispel",
        "A cast 1",
        "A refresh stack",
        "A stealth 40",
        "A attack 9",
        "A melee 2",
        "A ranged 11",
        "A dying 13",
        "A enter 20",
        "A leave 20",
        "A removed 22",
        "A apply 30",
        "A aura_remove 35",
        "A dispel 34",
    ] {
        assert!(text.contains(&format!("{tag};")), "{tag} missing in {text}");
    }
}

/// The mod's `Events.Random` word rides in chunk `0xF043`: after a load the next draw continues the
/// saved stream instead of restarting from the platform seed.
#[test]
fn the_random_stream_continues_after_a_load() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let (Some((mut api, _w1)), Some((mut again, _w2))) = (
        host(&install, "rngA", "seen = \"\"\n"),
        host(&install, "rngB", "seen = \"\"\n"),
    ) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    let draw = |api: &mut ScriptApi| -> String {
        api.eval("return Events.Random(1000000000)")
            .ok()
            .and_then(|v| v.first().cloned())
            .map(|v| format!("{v:?}"))
            .unwrap_or_default()
    };
    for _ in 0..3 {
        draw(&mut api);
    }
    let bytes = api
        .export_mod_state()
        .expect("plain data")
        .expect("a drawn stream is state to keep");
    again.import_mod_state(&bytes).expect("the chunk loads");
    assert_eq!(draw(&mut api), draw(&mut again), "the stream continues");
}

/// A handler that loops forever is stopped by the instruction budget, logged, and switched off
/// after three errors, and the sim goes on (EVENTS-01 4.5).
#[test]
fn a_runaway_handler_is_stopped_by_the_instruction_budget() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let script = r#"
seen = ""
Events.On("figure.death", function(e)
  seen = seen .. "x"
  while 1 do end
end)
"#;
    let Some((mut api, mut world)) = host(&install, "runaway", script) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    for round in 0..4 {
        let mut dead = unit(Cell { x: 40, y: 40 });
        dead.flags |= figure_flags::DEAD;
        world.insert(900 + round, dead);
        step_and_pump(&mut api, &mut world);
    }
    let death = sf_scriptapi::events::EventId::of("figure.death").unwrap();
    let handlers = api.events().handlers_of(death);
    assert_eq!(handlers[0].1, 3, "three budget errors");
    assert!(handlers[0].2, "switched off");
    assert_eq!(seen(&mut api), "xxx", "no fourth call");
}

/// A spell that is added and finished inside one pump never shows in the table: `spell.end`
/// still fires with reason `instant`, and `spell.add` carries its real origin (EVENTS-01 section 5).
#[test]
fn an_instant_spell_ends_with_the_reason_instant_and_add_has_its_origin() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let script = r#"
seen = ""
Events.On("spell.add", function(e) seen = seen .. "add " .. e.origin .. ";" end)
Events.On("spell.end", function(e) seen = seen .. "end " .. e.reason .. ";" end)
"#;
    let Some((mut api, mut world)) = host(&install, "instant", script) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    world.insert(900, unit(Cell { x: 40, y: 40 }));
    world.insert(901, unit(Cell { x: 41, y: 40 }));
    step_and_pump(&mut api, &mut world);
    let slot = world
        .add_spell(
            SpellRow::pain().id,
            SpellTarget::figure(900),
            SpellTarget::figure(901),
        )
        .expect("a slot");
    world.spell_done(slot);
    api.pump(&mut world);
    assert_eq!(seen(&mut api), "add effect;end instant;");
}
