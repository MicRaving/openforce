// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua helpers' machines, written through the class table, against the retail records of the
//! same machines (SCRIPT-01-T2): the table says what each constructor argument is.
//!
//! Needs the install, the corpus map and the T-001 rig saves; skips when any is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;

use sf_scriptapi::loader::FigureScript;
use sf_scriptapi::ScriptApi;

fn save_path(name: &str) -> Option<PathBuf> {
    let local = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/rig/saves/T-001")
        .join(name);
    let main =
        PathBuf::from(r"D:\spellforce_reconstruction\Rust\target\rig\saves\T-001").join(name);
    [local, main].into_iter().find(|p| p.is_file())
}

#[test]
fn lua_built_machines_export_to_the_retail_records() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install absent");
        return;
    };
    let Some(path) = save_path("Grarg~000_Greyfell start.sav") else {
        eprintln!("skipped: the T-001 saves are absent");
        return;
    };
    let bytes = std::fs::read(path).unwrap();
    let file = sf_save::SaveFile::parse(&bytes).unwrap();
    let dump = file.dump("000_Greyfell.sav").unwrap();
    let chunk = dump.chunk(0x1770, 0).unwrap();
    let saved =
        sf_save::gdstates::GdStateMachineTable::decode(&chunk.payload, chunk.version).unwrap();

    let mut api = ScriptApi::new(&install, 63).unwrap();
    let figs: Vec<FigureScript> = saved
        .entries
        .iter()
        .filter(|e| e.machine.words[1] > 22)
        .map(|e| FigureScript {
            npc_id: e.machine.words[1],
            x: 100,
            y: 100,
        })
        .collect();
    api.load(&figs);
    eprintln!("unmapped classes: {:?}", api.unmapped_classes());
    let out = api.export_chunks().unwrap();
    assert_eq!(out.machines.entries.len(), saved.entries.len());

    let mut mismatches: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut compared = 0usize;
    for mine in &out.machines.entries {
        let theirs = saved
            .entries
            .iter()
            .find(|e| e.machine.name == mine.machine.name)
            .unwrap_or_else(|| panic!("machine {} is not in the save", mine.machine.name.text()));
        assert_eq!(mine.machine.words[0], theirs.machine.words[0]);
        assert_eq!(mine.machine.words[1], theirs.machine.words[1]);
        assert_eq!(mine.machine.header[0], theirs.machine.header[0]);
        assert_eq!(mine.machine.header[2], theirs.machine.header[2]);
        assert_eq!(mine.words[1], theirs.words[1]);
        assert_eq!(mine.words[2], theirs.words[2]);
        for (ms, ts) in mine.machine.states.iter().zip(&theirs.machine.states) {
            assert_eq!(ms.name, ts.name);
            assert_eq!(ms.word, ts.word);
            if ms.transitions.len() != ts.transitions.len() {
                continue;
            }
            for (mt, tt) in ms.transitions.iter().zip(&ts.transitions) {
                if mt.name != tt.name
                    || mt.conditions.len() != tt.conditions.len()
                    || mt.actions.len() != tt.actions.len()
                {
                    continue;
                }
                assert_eq!(mt.words, tt.words);
                let mut pairs: Vec<(&str, bool, String, String)> = Vec::new();
                for (a, b) in mt.conditions.iter().zip(&tt.conditions) {
                    pairs.push((
                        a.class,
                        a.tag == b.tag,
                        format!("{:?}", a.fields),
                        format!("{:?}", b.fields),
                    ));
                }
                for (a, b) in mt.actions.iter().zip(&tt.actions) {
                    pairs.push((
                        a.class,
                        a.tag == b.tag,
                        format!("{:?}", a.fields),
                        format!("{:?}", b.fields),
                    ));
                }
                for (class, same_tag, mine_f, theirs_f) in pairs {
                    compared += 1;
                    if !same_tag || mine_f != theirs_f {
                        let e = mismatches
                            .entry(class.to_string())
                            .or_insert((0, String::new()));
                        e.0 += 1;
                        if e.1.is_empty() {
                            e.1 = format!("mine   {mine_f}\n        theirs {theirs_f}");
                        }
                    }
                }
            }
        }
    }
    eprintln!("compared {compared} nodes");
    for (class, (n, example)) in &mismatches {
        eprintln!("MISMATCH {class} x{n}: {example}");
    }
}
