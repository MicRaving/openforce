// SPDX-License-Identifier: GPL-3.0-or-later
//! A real playthrough's Liannon save (the owner's, copied under `target\script-r67\owner\`; the
//! file is game data and never committed). Reads `OPENFORCE_OWNER_SAVE` or the default copy and
//! skips when it is absent. r66: after a load the gates have their door leaves again, and Sunder's
//! dialog takes the sack of fish (item 2461) out of the loaded backpack.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::PathBuf;

use sf_game::{Cell, GridPlanner};
use sf_gamesave::LoadContext;
use sf_scriptapi::dialog::{DialogEvent, DialogOut};

fn sack_count(world: &sf_game::World) -> u32 {
    (0..4u16)
        .filter_map(|o| world.loot.inventory(o))
        .map(|b| b.count(2461))
        .sum()
}

#[test]
fn the_owners_liannon_save() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install absent");
        return;
    };
    let path = std::env::var_os("OPENFORCE_OWNER_SAVE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(
                // The 11-15 20:26 copy: the owner's later saves of the same name no longer
                // carry the sack (r66 fixed the delivery against this one).
                r"D:\spellforce_reconstruction\Rust\target\script-r66\owner\Aaargh~001_liannon.sav",
            )
        });
    let Ok(bytes) = std::fs::read(&path) else {
        eprintln!("skipped: no save copy");
        return;
    };
    let corpus = std::env::var_os("SPELLFORCE_CORPUS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked"));
    let read_map = |name: &str| std::fs::read(corpus.join(name.replace('\\', "/"))).ok();
    let catalog = sf_game::footprint::FootprintCatalog::from_database(
        &sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap(),
    );
    let ctx = LoadContext {
        jobs: common::job_table(&install),
        footprints: Some(&catalog),
        map_bytes: &read_map,
    };
    let (mut world, session) = sf_gamesave::load(&bytes, &ctx).unwrap();
    // The save is closed-gate state (objects 2013 / 2142 / 2013).
    for (x, y, kind) in [(66, 203, 2013), (160, 156, 2142), (227, 61, 2013)] {
        assert_eq!(
            world.map_objects.at(Cell::new(x, y)).map(|o| o.kind),
            Some(kind)
        );
    }
    // A machine-local save of another moment (the sack already delivered) is not this test's
    // starting state: skip rather than fail.
    if sack_count(&world) != 1 {
        eprintln!("skipped: this copy of the save no longer holds Tyrgar's sack");
        return;
    }

    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).unwrap();
    api.load_with(&[], &[]);
    api.import_chunks(&session.script_chunks().unwrap())
        .unwrap();
    for _ in 0..5 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    // The leaf is not saved: after the import every scripted gate has its closed door leaf again
    // (base: no leaf, the gate drew without a door - the owner's "all gates open").
    for (id, leaf) in [
        (3132u32, "GateSmallClose"),
        (3164, "StoneGateSmallClose"),
        (3766, "GateSmallClose"),
    ] {
        let leaves: Vec<String> = api
            .cutscene()
            .object_effects
            .get(&id)
            .map(|l| l.iter().map(|e| e.name.clone()).collect())
            .unwrap_or_default();
        assert_eq!(leaves, [leaf], "the closed leaf of gate script {id}");
    }

    // Sunder's dialog on the restored host, answer 2 when offered else the first.
    api.dialog_event(1390, DialogEvent::Begin);
    for _ in 0..400 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
        for o in api.take_dialog() {
            match o {
                DialogOut::End { .. } => api.dialog_event(1390, DialogEvent::End),
                DialogOut::Talk { talk, .. } => {
                    eprintln!(
                        "Sunder: {} -> {:?}",
                        talk.message.tag,
                        talk.answers.iter().map(|a| a.id).collect::<Vec<_>>()
                    );
                    if let Some(a) = talk
                        .answers
                        .iter()
                        .find(|a| a.id == 2)
                        .or_else(|| talk.answers.first())
                    {
                        api.dialog_event(1390, DialogEvent::Answer(a.id));
                    }
                }
            }
        }
    }
    eprintln!("sacks after the dialog: {}", sack_count(&world));
    assert_eq!(sack_count(&world), 0, "Sunder took the sack");
}
