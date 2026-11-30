// SPDX-License-Identifier: GPL-3.0-or-later
//! Script state in saves (SCRIPT-01-T2): the state-machine table, the script variables and the
//! quest book of the retail `Grarg~000_Greyfell` saves load into the host, write back byte for
//! byte, and a host that ran on from a load reloads into the same run.
//!
//! Needs the install, the corpus map and the T-001 rig saves; skips when any is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::PathBuf;

use sf_game::{GridPlanner, World};
use sf_gamesave::scripts::{encode_script_vars, ScriptChunks};
use sf_gamesave::{LoadContext, SaveSession};
use sf_save::gdstates::GdStateMachineTable;
use sf_scriptapi::persist::PUMP_VAR;
use sf_scriptapi::ScriptApi;

const SAVES: &str = r"D:\spellforce_reconstruction\Rust\target\rig\saves\T-001";

fn save_path(name: &str) -> Option<PathBuf> {
    let local = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/rig/saves/T-001")
        .join(name);
    let main = PathBuf::from(SAVES).join(name);
    [local, main].into_iter().find(|p| p.is_file())
}

struct Loaded {
    install: PathBuf,
    world: World,
    session: SaveSession,
    chunks: ScriptChunks,
    bytes: Vec<u8>,
}

fn load(name: &str) -> Option<Loaded> {
    let install = common::install_root()?;
    let path = save_path(name)?;
    let bytes = std::fs::read(path).ok()?;
    let jobs = common::job_table(&install);
    let corpus = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked"));
    let read_map = |name: &str| std::fs::read(corpus.join(name.replace('\\', "/"))).ok();
    let ctx = LoadContext {
        jobs,
        footprints: None,
        map_bytes: &read_map,
    };
    let (world, session) = sf_gamesave::load(&bytes, &ctx).ok()?;
    let chunks = session.script_chunks().unwrap();
    Some(Loaded {
        install,
        world,
        session,
        chunks,
        bytes,
    })
}

/// The payload of one chunk of a dump of the source save.
fn payload(l: &Loaded, dump: &str, id: u16) -> Vec<u8> {
    let f = sf_save::SaveFile::parse(&l.bytes).unwrap();
    f.dump(dump).unwrap().chunk(id, 0).unwrap().payload.clone()
}

fn restored(l: &Loaded) -> ScriptApi {
    let mut api = ScriptApi::new(&l.install, 63).unwrap();
    api.import_chunks(&l.chunks).unwrap();
    api
}

#[test]
fn a_load_restores_every_machine_state_of_the_save() {
    let Some(l) = load("Grarg~000_Greyfell levelup.sav") else {
        eprintln!("skipped: install, corpus or the T-001 saves are absent");
        return;
    };
    let api = restored(&l);
    assert!(api.is_loaded());
    let model = api.model();
    assert_eq!(model.machines.len(), l.chunks.machines.entries.len());
    let mut idle = 0;
    for (m, e) in model.machines.iter().zip(&l.chunks.machines.entries) {
        assert_eq!(m.name, e.machine.name.text());
        assert_eq!(m.npc_id, e.machine.words[1]);
        let cur = m.current.map(|c| model.states[c].id);
        assert_eq!(cur, Some(e.machine.words[2]), "{}", m.name);
        assert_eq!(m.states.len(), e.machine.states.len(), "{} states", m.name);
        if e.machine.words[2] == 1 {
            idle += 1;
        }
    }
    assert!(idle > 20, "many machines idle at tick 8911, got {idle}");
    // The machine of Randolf's cutscene state is not idle in this save.
    assert!(model
        .machines
        .iter()
        .any(|m| m.current.map(|c| model.states[c].id) != Some(1)));
    // No Lua file ran: no script error, no log.
    assert!(api.errors().is_empty());
}

#[test]
fn an_unchanged_load_writes_the_chunks_back_byte_for_byte() {
    let Some(l) = load("Grarg~000_Greyfell levelup.sav") else {
        eprintln!("skipped: install, corpus or the T-001 saves are absent");
        return;
    };
    let api = restored(&l);
    let out = api.export_chunks().unwrap();
    assert_eq!(
        out.machines.encode(),
        payload(&l, "000_Greyfell.sav", 0x1770),
        "the 0x1770 table"
    );
    assert_eq!(
        out.quests.encode(),
        payload(&l, "DB.sav", 0x812),
        "the quest book"
    );
    // The variables are the save's plus the host's own row.
    let mut vars = out.vars.clone();
    let before = vars.rows.len();
    vars.rows.retain(|r| r.name != PUMP_VAR);
    assert_eq!(vars.rows.len() + 1, before);
    assert_eq!(
        encode_script_vars(&vars),
        payload(&l, "DB.sav", 0x7F5),
        "the 0x07F5 variables"
    );
}

#[test]
fn the_session_writes_a_save_that_loads_the_same_machines() {
    let Some(l) = load("Grarg~000_Greyfell levelup.sav") else {
        eprintln!("skipped: install, corpus or the T-001 saves are absent");
        return;
    };
    let api = restored(&l);
    let chunks = api.export_chunks().unwrap();
    let bytes = l.session.save_with_scripts(&l.world, &chunks).unwrap();
    let again = sf_save::SaveFile::parse(&bytes).unwrap();
    let dump = again.dump("000_Greyfell.sav").unwrap();
    let c = dump.chunk(0x1770, 0).unwrap();
    let table = GdStateMachineTable::decode(&c.payload, c.version).unwrap();
    assert_eq!(table, l.chunks.machines);
    // The extra variable is in the written file and nowhere else changed.
    let db = again.dump("DB.sav").unwrap();
    let vars =
        sf_save::scriptvars::ScriptVarTable::decode(&db.chunk(0x7F5, 0).unwrap().payload).unwrap();
    assert!(vars.rows.iter().any(|r| r.name == PUMP_VAR));
}

fn signature(api: &ScriptApi) -> String {
    let m = api.model();
    let mut s = String::new();
    for mach in &m.machines {
        s += &format!("{}:{:?};", mach.name, mach.current.map(|c| m.states[c].id));
    }
    // Removed transitions are not in a save, so they are not in a reloaded host either.
    let live = m.transitions.iter().filter(|t| !t.removed).count();
    s += &format!("live transitions {live};");
    s
}

#[test]
fn a_host_that_ran_on_reloads_into_the_same_run() {
    let (Some(l), Some(l2)) = (
        load("Grarg~000_Greyfell levelup.sav"),
        load("Grarg~000_Greyfell levelup.sav"),
    ) else {
        eprintln!("skipped: install, corpus or the T-001 saves are absent");
        return;
    };
    // Straight: restore, then run 400 ticks. Split: restore, run 150, export, import into a
    // fresh host, run the rest.
    let mut straight = restored(&l);
    let mut split = restored(&l2);
    let install = l.install.clone();
    let mut straight_world = l.world;
    let mut split_world = l2.world;
    let mut planner = GridPlanner;
    let mut effects_split = 0usize;
    for tick in 0..400 {
        straight_world.step(&mut planner);
        straight.pump(&mut straight_world);
        split_world.step(&mut planner);
        split.pump(&mut split_world);
        if tick == 149 {
            let chunks = split.export_chunks().unwrap();
            effects_split = split.effects().len();
            let mut fresh = ScriptApi::new(&install, 63).unwrap();
            fresh.import_chunks(&chunks).unwrap();
            split = fresh;
        }
    }
    assert_eq!(signature(&straight), signature(&split));
    // Everything a save keeps - machines, variables, quests and the host's run state - is the same.
    let (a, b) = (
        straight.export_chunks().unwrap(),
        split.export_chunks().unwrap(),
    );
    assert_eq!(a.machines.encode(), b.machines.encode());
    assert_eq!(encode_script_vars(&a.vars), encode_script_vars(&b.vars));
    assert_eq!(a.quests, b.quests);
    for f in straight.fired() {
        eprintln!("fired {:?}", f);
    }
    eprintln!(
        "fired {} effects {} vars {}",
        straight.fired().len(),
        straight.effects().len(),
        a.vars.rows.len()
    );
    assert_eq!(straight_world.state_hash(), split_world.state_hash());
    // The straight host saw at least what the split one saw before the reload.
    assert!(straight.effects().len() >= effects_split);
    assert_eq!(
        straight.effects().len(),
        effects_split + split.effects().len(),
        "the effects after the reload are the straight run's remainder"
    );
}
