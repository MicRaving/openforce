// SPDX-License-Identifier: GPL-3.0-or-later
//! The map's npc table and a restored machine table that lacks machines (SCRIPT-01-45, r68):
//! the check finds the scripted npcs a short table lacks, the graft adds exactly those from the
//! platform's first-load table with entry ids after the restored ones, and a host restored from
//! a save spawns a vanished npc's `Spawn{UnitId = self}` from the map's table.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::figure::{Cell, Figure};
use sf_game::{GridPlanner, JobTable, MapGrid, World};
use sf_save::gdstates::{GdStateMachine, GdStateMachineEntry, GdStateMachineTable};
use sf_save::wstr::WStr;
use sf_scriptapi::loader::NpcPlacement;
use sf_scriptapi::persist::{graft_machines, missing_npc_machines};

fn name(text: &str) -> WStr {
    let bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    WStr::from_bytes(&bytes).unwrap()
}

fn entry(id: u32, npc: u32) -> GdStateMachineEntry {
    GdStateMachineEntry {
        id,
        words: [id, 1, npc],
        machine: GdStateMachine {
            name: name(&format!("_NPC_{npc}")),
            words: [1, npc, 0, 0],
            header: [1, id, 1],
            states: Vec::new(),
        },
    }
}

fn table(npcs: &[u32]) -> GdStateMachineTable {
    GdStateMachineTable {
        version: 13,
        entries: npcs
            .iter()
            .enumerate()
            .map(|(i, &n)| entry(i as u32, n))
            .collect(),
    }
}

fn placed(npc: u32) -> NpcPlacement {
    NpcPlacement {
        npc_id: npc,
        unit: 823,
        cell: Cell::new(10, 10),
        clan: 0,
    }
}

#[test]
fn a_short_table_lacks_the_scripted_npcs_and_gets_exactly_those() {
    // The restored table (the owner's Liannon: the troops' machines missing).
    let mut restored = table(&[0, 1, 1392, 1240]);
    let placements: Vec<NpcPlacement> = [1392, 1240, 1406, 1608, 4242].map(placed).to_vec();
    // 4242 has no script on the platform: never a machine of its own.
    let scripted = [1392, 1240, 1406, 1608];
    let missing = missing_npc_machines(&restored, &scripted, &placements);
    assert_eq!(missing, vec![1406, 1608]);

    // The platform loaded afresh has every machine; only the missing ones are taken.
    let fresh = table(&[0, 1, 1392, 1240, 1406, 1608]);
    let added = graft_machines(&mut restored, &fresh, &missing);
    assert_eq!(added, 2);
    let npcs: Vec<u32> = restored
        .entries
        .iter()
        .map(|e| e.machine.words[1])
        .collect();
    assert_eq!(npcs, vec![0, 1, 1392, 1240, 1406, 1608]);
    // Entry ids continue after the restored table's own (no clash with a restored id).
    let ids: Vec<u32> = restored.entries.iter().map(|e| e.id).collect();
    assert_eq!(ids, vec![0, 1, 2, 3, 4, 5]);
    assert_eq!(restored.entries[4].words[0], 4);
    assert_eq!(restored.entries[5].machine.header[1], 5);

    // A whole table is left alone.
    assert!(missing_npc_machines(&restored, &scripted, &placements).is_empty());
}

#[test]
fn a_restored_host_spawns_a_vanished_npc_from_the_maps_table() {
    // The owner's chain: npc 1608 was vanished at `_INIT` before the save, so after the load no
    // figure carries it. `Spawn{NpcId = 1608, UnitId = self}` (the respawn system's) must still
    // build the npc's unit - the engine resolved it against the map's npc table (0x008D3E00).
    // Base (r67): no figure was built.
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    let mut world = World::new(MapGrid::flat(256), JobTable::from_millis(&[]));
    // Some other npc stands on the map; 1608 has no figure at all.
    let slot = world.free_slot().unwrap();
    world.insert(
        slot,
        Figure {
            npc_id: 1392,
            unit_id: 628,
            cell: Cell::new(126, 115),
            destination: Cell::new(126, 115),
            ..Figure::default()
        },
    );
    // A restored host: the helpers are defined, then the table comes back from a save (an
    // import runs no nXXXX.lua and starts the pump afresh: no npc has been seen).
    api.load(&sf_scriptapi::loader::figures_of(&world));
    let chunks = api.export_chunks().expect("exportable");
    api.import_chunks(&chunks).unwrap();
    api.seed_npc_table(&[NpcPlacement {
        npc_id: 1608,
        unit: 823,
        cell: Cell::new(127, 87),
        clan: 0,
    }]);
    assert_eq!(api.npc_unit(1608), Some(823));
    api.eval(r#"m = GdsMain:CreateStateMachine("_NPC_1608s", 1, 1608, 0, 0)"#)
        .unwrap();
    api.eval(r#"a = m:CreateState(0, "a")"#).unwrap();
    api.eval(r#"t = a:CreateTransition("spawn", a)"#).unwrap();
    api.eval(
        r#"t:AddAction(Spawn{NpcId = 1608, UnitId = 0, X = 154, Y = 115, Target = -1, Range = 0, Clan = 0})"#,
    )
    .unwrap();
    for _ in 0..3 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    let back = world
        .find_npc(1608)
        .and_then(|i| world.figure(i))
        .expect("the vanished npc is built from the map's table");
    assert_eq!(back.unit_id, 823);
}
