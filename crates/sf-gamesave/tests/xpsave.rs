// SPDX-License-Identifier: GPL-3.0-or-later
//! The hero's level, experience and points through saves (FIG-STAT-T6): the T-001 saves' hero
//! blocks and the progress words' round trip. Skips without the saves.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_gamesave::lootsave;

fn saves_dir() -> PathBuf {
    let local = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/rig/saves/T-001");
    if local.exists() {
        local
    } else {
        Path::new(r"D:\spellforce_reconstruction\Rust").join("target/rig/saves/T-001")
    }
}

#[test]
fn the_t001_hero_blocks_carry_level_xp_and_points() {
    let mut seen = 0;
    for name in [
        "Grarg~000_Greyfell start.sav",
        "Grarg~000_Greyfell levelup.sav",
        "Grarg~000_Greyfell.sav",
        "Grarg~AUTOSAVE.sav",
    ] {
        let Ok(bytes) = std::fs::read(saves_dir().join(name)) else {
            continue;
        };
        let save = sf_save::SaveFile::parse(&bytes).unwrap();
        let db = save.dump("DB.sav").unwrap();
        let block = &db.chunk(0x07D0, 0).unwrap().payload;
        let p = lootsave::progress_of(block).unwrap();
        println!("{name}: {p:?}");
        seen += 1;
        assert!(p.level >= 1);
    }
    if seen == 0 {
        println!("skip: no T-001 saves");
    }
}

#[test]
fn progress_words_round_trip_through_a_block() {
    let mut block = vec![0u8; lootsave::HERO_BLOCK_BYTES];
    let p = sf_game::experience::HeroProgress {
        level: 7,
        xp: 2_600,
        stat_points: 15,
        ability_points: 6,
    };
    lootsave::apply_progress(&mut block, p);
    assert_eq!(lootsave::progress_of(&block), Some(p));
    assert_eq!(block[4], 7);
}

#[test]
fn the_kill_counters_round_trip_and_match_the_t001_kills() {
    let rows = vec![(100u32, 750u16, 7u32), (100, 777, 1), (101, 5, 2)];
    assert_eq!(
        lootsave::decode_kills(&lootsave::encode_kills(&rows)),
        Some(rows)
    );
    assert_eq!(lootsave::decode_kills(&[0; 7]), None);
    let Ok(bytes) = std::fs::read(saves_dir().join("Grarg~000_Greyfell levelup.sav")) else {
        println!("skip: no T-001 saves");
        return;
    };
    let save = sf_save::SaveFile::parse(&bytes).unwrap();
    let db = save.dump("DB.sav").unwrap();
    let rows =
        lootsave::decode_kills(&db.chunk(lootsave::KILLS_CHUNK, 0).unwrap().payload).unwrap();
    // Kills until the level-up save: 750 x7, 1002 x2 and one each of 777, 779, 1082, 1148.
    let want = [
        (750u16, 7u32),
        (777, 1),
        (779, 1),
        (1002, 2),
        (1082, 1),
        (1148, 1),
    ];
    let got: Vec<(u16, u32)> = rows.iter().map(|(_, u, n)| (*u, *n)).collect();
    assert_eq!(got, want);
}
