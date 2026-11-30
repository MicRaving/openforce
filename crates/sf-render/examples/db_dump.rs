// SPDX-License-Identifier: GPL-3.0-or-later
//! Dump the game database to JSON (`db_dump <out.json>`), for looking rows up. A tool.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

fn main() {
    let out = PathBuf::from(std::env::args().nth(1).expect("out.json"));
    let install =
        PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").expect("SPELLFORCE_INSTALL"));
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    std::fs::write(out, sf_data::dump::dump_string(&db)).unwrap();
}
