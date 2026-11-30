// SPDX-License-Identifier: GPL-3.0-or-later
//! The spell inventory of the install (SPELL-01-T2): every spell row of GameData chunk 2002 with
//! its line (chunk 2054), its handler (the spell job of SPELL-01-09) and whether a handler runs
//! it here. With `OPENFORCE_SPELL_DUMP=<file>` the table is written as tab-separated text.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;
use std::fmt::Write as _;

use common::install_root;
use sf_game::spells::{handler_kind, spell_job, SpellCatalog};

#[test]
fn every_spell_line_of_the_install_has_a_handler() {
    let Some(install) = install_root() else {
        println!("skip: install absent");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = SpellCatalog::from_database(&db);
    assert!(catalog.len() > 1000, "the install has its spell table");

    // line -> (spells, first id, the spell job)
    let mut lines: BTreeMap<u16, (u32, u16)> = BTreeMap::new();
    for row in catalog.rows() {
        let e = lines.entry(row.line).or_insert((0, row.id));
        e.0 += 1;
    }
    let mut dump = String::new();
    let mut unhandled = Vec::new();
    let mut jobless = Vec::new();
    for (line, (count, first)) in &lines {
        let job = spell_job(*line);
        let kind = handler_kind(job);
        let row = catalog.row(*first).unwrap();
        let school = catalog.line(*line).map_or(0, |l| l.school);
        let handle = catalog.line(*line).map_or("", |l| l.ui_handle.as_str());
        writeln!(
            dump,
            "{line}\t{handle}\t{school}\t{count}\t{first}\t{job}\t{kind:?}\t{}/{}\t{:?}",
            row.relation, row.target_kind, row.params
        )
        .unwrap();
        if job == 0 {
            jobless.push(*line);
        } else if kind.is_none() {
            unhandled.push(*line);
        }
    }
    if let Ok(path) = std::env::var("OPENFORCE_SPELL_DUMP") {
        std::fs::write(path, &dump).unwrap();
    }
    println!(
        "{} lines, {} spells; no spell job: {jobless:?}; no handler here: {unhandled:?}",
        lines.len(),
        catalog.len()
    );
    // Every spell job the data uses runs (spells2-l1: 0 of 159 missing).
    assert!(
        unhandled.is_empty(),
        "lines without a handler: {unhandled:?}"
    );
}
