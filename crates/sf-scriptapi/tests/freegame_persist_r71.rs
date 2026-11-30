// SPDX-License-Identifier: GPL-3.0-or-later
//! The free game's own script state in a save (lane freefix2-final, F3-11): `script/p6666/`
//! (every Coop map's platform, FREEGAME-01-02) builds its machines from
//! `GdsRtsCoopSpawnSystem.lua` and its quests; F7 reported "no save layout for condition class
//! CGdsObjectExistXY" and loaded the older state. This walks the platform the way
//! `persist_roundtrip_all.rs` walks a campaign's: every script id of the platform as a figure,
//! export, import into a fresh host, and compare the machines.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::{Path, PathBuf};

use sf_scriptapi::loader::FigureScript;
use sf_scriptapi::ScriptApi;

/// Every script id of `script/p<platform>/` in the corpus (above the platform's own 0..=22).
fn npc_ids(dir: &Path) -> Vec<u32> {
    let mut ids = std::collections::BTreeSet::new();
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    for e in read.filter_map(Result::ok) {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        let Some(rest) = name.strip_prefix('n') else {
            continue;
        };
        if !name.ends_with(".lua") {
            continue;
        }
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(id) = digits.parse::<u32>() {
            if id > 22 {
                ids.insert(id);
            }
        }
    }
    ids.into_iter().collect()
}

fn script_dir(corpus: &Path, platform: u32) -> Option<PathBuf> {
    std::fs::read_dir(corpus.join("script"))
        .ok()?
        .filter_map(Result::ok)
        .find(|e| {
            e.file_name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .strip_prefix('p')
                .and_then(|n| n.parse::<u32>().ok())
                == Some(platform)
        })
        .map(|e| e.path())
}

/// The host built as a load builds it, with the platform's scripts as figures.
fn host(install: &Path, dir: &Path, platform: u32) -> Option<ScriptApi> {
    let figures: Vec<FigureScript> = npc_ids(dir)
        .into_iter()
        .map(|npc_id| FigureScript {
            npc_id,
            x: 10,
            y: 10,
        })
        .collect();
    let mut api = ScriptApi::new(install, platform).ok()?;
    api.load(&figures);
    Some(api)
}

#[test]
fn the_free_games_own_machines_round_trip() {
    let Some(install) = common::install_root() else {
        println!("skip: install absent");
        return;
    };
    let Some(corpus) = common::corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    // The platforms a free-game map runs (FREEGAME-01-02: the map's table-2052 platform, else
    // 6666): the coop maps' 6666 and the `map\LanFreeGame\` family's own.
    let mut walked = 0;
    for platform in [309u32, 310, 6666].into_iter().chain(65..=75) {
        let Some(dir) = script_dir(&corpus, platform) else {
            continue;
        };
        let Some(built) = host(&install, &dir, platform) else {
            continue;
        };
        walked += 1;
        let unmapped = built.unmapped_classes();
        println!(
            "platform {platform}: machines {} unmapped {unmapped:?}",
            built.model().machines.len()
        );
        assert!(
            unmapped.is_empty(),
            "platform {platform}: every class of the free game's machines has a save layout: \
             {unmapped:?}"
        );
        round_trip(platform, &install, &built);
    }
    assert!(walked > 0, "a free-game platform was walked");
}

/// Export, import into a fresh host of the same platform, and compare the machines' structure.
fn round_trip(platform: u32, install: &Path, built: &ScriptApi) {
    let chunks = built
        .export_chunks()
        .unwrap_or_else(|e| panic!("platform {platform}: the scripts export: {e}"));
    let mut fresh = ScriptApi::new(install, platform).expect("a fresh host");
    fresh.load_with(&[], &[]);
    fresh
        .import_chunks(&chunks)
        .unwrap_or_else(|e| panic!("platform {platform}: the scripts import: {e}"));
    let (a, b) = (built.model(), fresh.model());
    assert_eq!(
        a.machines.len(),
        b.machines.len(),
        "platform {platform}: every machine comes back"
    );
    for m in &a.machines {
        let twin = b
            .machines
            .iter()
            .find(|t| t.kind == m.kind && t.npc_id == m.npc_id && t.name == m.name);
        assert!(
            twin.is_some(),
            "platform {platform}: machine {} (npc {}) is gone",
            m.name,
            m.npc_id
        );
        let twin = twin.expect("just checked");
        assert_eq!(
            m.states.len(),
            twin.states.len(),
            "platform {platform}: {}: states stay",
            m.name
        );
        for (si, ti) in m.states.iter().zip(&twin.states) {
            let (s, t) = (&a.states[*si], &b.states[*ti]);
            assert_eq!(s.name, t.name, "{}: state name", m.name);
            assert_eq!(
                s.transitions.len(),
                t.transitions.len(),
                "platform {platform}: {}/{}: transitions stay",
                m.name,
                s.name
            );
            for (xi, yi) in s.transitions.iter().zip(&t.transitions) {
                let (x, y) = (&a.transitions[*xi], &b.transitions[*yi]);
                assert_eq!(x.name, y.name, "{} / {}: transition", m.name, s.name);
                assert_eq!(
                    x.conditions.len(),
                    y.conditions.len(),
                    "platform {platform}: {} / {} / {}: conditions stay",
                    m.name,
                    s.name,
                    x.name
                );
                assert_eq!(
                    x.actions.len(),
                    y.actions.len(),
                    "platform {platform}: {} / {} / {}: actions stay",
                    m.name,
                    s.name,
                    x.name
                );
            }
        }
    }
}
