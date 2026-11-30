// SPDX-License-Identifier: GPL-3.0-or-later
//! The export for the original SpellForce and its check (`sf_mod::original`,
//! `docs/MODDING-COMPAT.md`). Every input is synthetic and every output goes to a temp folder:
//! no game data, and no `.cff` anywhere in the repository.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_data::Database;
use sf_mod::original::check::{check, Context};
use sf_mod::original::dest::MARKER;
use sf_mod::original::folder::{original_map_path, MapIndex};
use sf_mod::original::{export, Level, Note, Parts, Request};

/// An Ogg Vorbis tone (`crates/sf-audio/tests/fixtures`: made by ffmpeg, not game data).
const VORBIS: &[u8] = include_bytes!("../../sf-audio/tests/fixtures/tone_mono_22k_ogg.sample");

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("of-original-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn write(&self, rel: &str, bytes: &[u8]) {
        let path = self.path(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A v2 database: `(chunk id, version, payload)`.
fn cff(chunks: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
    for word in [2u32, 1, 2, 0] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    for (id, version, payload) in chunks {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&version.to_le_bytes());
        out.extend_from_slice(payload);
    }
    out
}

/// A record of `size` bytes with a little-endian `u16` at each given offset.
fn record(size: usize, words: &[(usize, u16)]) -> Vec<u8> {
    let mut r = vec![0u8; size];
    for (at, value) in words {
        r[*at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    r
}

/// Spells (line 1), units (id 10), racevalues (race 1), spell lines (line 1) and one chunk the
/// parser does not decode.
fn base_database() -> Vec<u8> {
    let mut race = vec![0u8; 27];
    race[0] = 1;
    cff(&[
        (2002, 3, record(76, &[(0, 1), (2, 1)])),
        (2054, 5, record(75, &[(0, 1)])),
        (2022, 3, race),
        (2024, 8, record(64, &[(0, 10), (4, 5)])),
        (9000, 1, vec![9, 8, 7]),
    ])
}

/// A v3 map with one unit placement (chunk `0xC` v4, 13 bytes) of `unit` at (3, 4).
fn map_with_unit(unit: u16) -> Vec<u8> {
    let mut placement = record(13, &[(0, 3), (2, 4), (6, unit)]);
    placement[12] = 0;
    let chunks: Vec<(u32, u16, Vec<u8>)> = vec![(0xC, 4, placement)];
    let mut out = Vec::new();
    out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
    for word in [3u32, 1, chunks.len() as u32, 0] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    for (id, version, payload) in chunks {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&version.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&payload);
    }
    out
}

/// A 4x4 KTX2 BC7 picture.
fn ktx2() -> Vec<u8> {
    sf_image::ktx2::Ktx2Image {
        format: sf_image::ktx2::Ktx2Format::Bc7Srgb,
        width: 4,
        height: 4,
        levels: vec![vec![0x40; 16]],
        alpha: sf_image::ktx2::AlphaClass::Opaque,
        verdicts: None,
    }
    .write(3)
    .unwrap()
}

/// An install with the database and one original map.
fn install(scratch: &Scratch) -> PathBuf {
    scratch.write("game/data/GameData.cff", &base_database());
    scratch.write("game/map/Campaign/000_Greyfell.map", &map_with_unit(10));
    scratch.path("game")
}

fn manifest(scratch: &Scratch, dir: &str, id: &str, extra: &str) {
    scratch.write(
        &format!("{dir}/sfmod.json"),
        format!(r#"{{"id":"{id}","version":"1.2.0","author":"A \"B\""{extra}}}"#).as_bytes(),
    );
}

fn request(scratch: &Scratch, install: &Path, parts: Parts) -> Request {
    Request {
        mod_dir: scratch.path("mod"),
        out: scratch.path("out"),
        install: Some(install.to_path_buf()),
        parts,
    }
}

const ALL: Parts = Parts {
    folder: true,
    convert: true,
    gamedata: true,
    stub: true,
};

fn has(notes: &[Note], row: &str, level: Level) -> bool {
    notes.iter().any(|n| n.row == row && n.level == level)
}

fn files_under(dir: &Path) -> Vec<String> {
    sf_mod::original::walk::files(dir)
        .unwrap()
        .into_iter()
        .map(|f| f.rel)
        .collect()
}

#[test]
fn the_folder_part_lays_the_mod_out_under_the_originals_paths() {
    let s = Scratch::new("folder");
    let game = install(&s);
    manifest(
        &s,
        "mod",
        "demo",
        r#","scripts":[{"script":"script/mod/init.lua"}]"#,
    );
    s.write("mod/maps/000_Greyfell_edited.map", &map_with_unit(10));
    s.write("mod/maps/Nowhere_edited.map", &map_with_unit(10));
    s.write("mod/map/EmberRoad/e1.map", &map_with_unit(10));
    s.write("mod/campaign.json", b"{}");
    s.write("mod/script/p63/n1.lua", b"x = 1\n");
    s.write("mod/script/mod/init.lua", b"x = 1\n");
    s.write("mod/script/new55.lua", b"--!lua55\nlocal x = 1\n");
    s.write("mod/texture/cloth.ktx2", &ktx2());
    s.write("mod/texture/cloth.r.ktx2", &ktx2());
    s.write("mod/sound/bell.ogg", VORBIS);
    s.write("mod/sound/horn.mp3", b"ID3 kept as it is");
    s.write("mod/textures_hd/x.ktx2", &ktx2());
    s.write("mod/videos/intro.mp4", b"v");
    s.write("mod/tuning.conf", b"a=1");
    s.write("mod/ui/layout/hud.json", b"{}");
    s.write("mod/data/2024.json", br#"{"rows":[]}"#);
    s.write("mod/imports.json", b"{}");

    let done = export(&request(
        &s,
        &game,
        Parts {
            gamedata: false,
            stub: false,
            ..ALL
        },
    ))
    .unwrap();
    assert!(!done.refused(), "{:?}", done.collisions);
    let mut written = done.written.clone();
    written.sort();
    assert_eq!(
        written,
        [
            "map/Campaign/000_Greyfell.map",
            "map/EmberRoad/e1.map",
            "script/p63/n1.lua",
            "sfsf/campaigns/demo.json",
            "sound/bell.wav",
            "sound/horn.mp3",
            "texture/cloth.dds",
        ]
    );
    let dds = std::fs::read(s.path("out/texture/cloth.dds")).unwrap();
    let decoded = sf_image::decode_dds(&dds).unwrap();
    assert_eq!((decoded.width, decoded.height), (4, 4));
    let wav = std::fs::read(s.path("out/sound/bell.wav")).unwrap();
    let back = sf_audio::decode::decode(&wav).unwrap();
    let source = sf_audio::decode::decode(VORBIS).unwrap();
    assert_eq!(
        (back.channels, back.sample_rate, back.frames),
        (source.channels, source.sample_rate, source.frames)
    );
    assert_eq!(back.raw, source.raw);
    for row in ["M2", "A1", "A3", "C1"] {
        assert!(
            has(&done.notes, row, Level::Info),
            "{row}: {:?}",
            done.notes
        );
    }
    assert!(has(&done.notes, "M2", Level::Error), "the unknown map");
    assert!(has(&done.notes, "S3", Level::Error));
    for row in ["P4", "P5", "A5", "A6"] {
        assert!(has(&done.notes, row, Level::Warning), "{row}");
    }
    assert!(has(&done.notes, "P2", Level::Info));
    let report = std::fs::read_to_string(done.report.unwrap()).unwrap();
    assert!(report.contains("seen in the original game"), "{report}");
    assert!(report.contains("[A1]"));
}

#[test]
fn without_conversion_ktx2_and_ogg_are_left_out_with_their_rows() {
    let s = Scratch::new("noconvert");
    let game = install(&s);
    manifest(&s, "mod", "demo", "");
    s.write("mod/texture/cloth.ktx2", &ktx2());
    s.write("mod/sound/bell.ogg", VORBIS);
    s.write("mod/script/a.lua", b"x = 1\n");
    let parts = Parts {
        folder: true,
        convert: false,
        gamedata: false,
        stub: false,
    };
    let done = export(&request(&s, &game, parts)).unwrap();
    assert_eq!(done.written, ["script/a.lua"]);
    assert!(has(&done.notes, "A1", Level::Error));
    assert!(has(&done.notes, "A3", Level::Error));
}

#[test]
fn two_files_on_one_path_refuse_the_export_and_write_nothing() {
    let s = Scratch::new("collide");
    let game = install(&s);
    manifest(&s, "mod", "demo", "");
    s.write("mod/texture/cloth.ktx2", &ktx2());
    s.write("mod/texture/cloth.dds", b"another picture");
    let done = export(&request(&s, &game, ALL)).unwrap();
    assert!(done.refused());
    assert_eq!(done.collisions[0].path, "texture/cloth.dds");
    assert!(done.written.is_empty());
    assert!(!s.path("out").exists());
}

#[test]
fn a_second_mod_into_the_same_folder_collides_only_on_different_content() {
    let s = Scratch::new("twomods");
    let game = install(&s);
    let folder_only = Parts {
        gamedata: false,
        stub: false,
        ..ALL
    };
    manifest(&s, "mod", "first", "");
    s.write("mod/script/sql_sound.lua", b"x = 1\n");
    s.write("mod/script/old.lua", b"x = 1\n");
    assert!(!export(&request(&s, &game, folder_only)).unwrap().refused());

    manifest(&s, "other", "second", "");
    s.write("other/script/sql_sound.lua", b"x = 2\n");
    let mut second = request(&s, &game, folder_only);
    second.mod_dir = s.path("other");
    let refused = export(&second).unwrap();
    assert_eq!(refused.collisions.len(), 1);
    assert!(refused.collisions[0].why.contains("\"first\""));
    assert_eq!(
        std::fs::read(s.path("out/script/sql_sound.lua")).unwrap(),
        b"x = 1\n"
    );
    s.write("other/script/sql_sound.lua", b"x = 1\n");
    assert!(!export(&second).unwrap().refused(), "identical content");

    // A re-export of the first mod removes what it no longer ships and keeps the shared file.
    std::fs::remove_file(s.path("mod/script/old.lua")).unwrap();
    let again = export(&request(&s, &game, folder_only)).unwrap();
    assert_eq!(again.removed, ["script/old.lua"]);
    assert!(s.path("out/script/sql_sound.lua").is_file());

    // A file the author put there is never overwritten.
    s.write("out/script/hand.lua", b"mine");
    s.write("mod/script/hand.lua", b"theirs");
    let refused = export(&request(&s, &game, folder_only)).unwrap();
    assert!(refused.refused());
    assert_eq!(
        std::fs::read(s.path("out/script/hand.lua")).unwrap(),
        b"mine"
    );
}

#[test]
fn the_export_folder_is_never_the_game_the_mod_or_a_foreign_folder() {
    let s = Scratch::new("dest");
    let game = install(&s);
    manifest(&s, "mod", "demo", "");
    s.write("mod/script/a.lua", b"x = 1\n");
    let before = files_under(&game);
    for bad in ["game", "game/data", "game/export", "mod", "mod/export"] {
        let mut r = request(&s, &game, ALL);
        r.out = s.path(bad);
        assert!(export(&r).is_err(), "{bad} must be refused");
    }
    let mut holds_both = request(&s, &game, ALL);
    holds_both.out = s.0.clone();
    assert!(export(&holds_both).is_err());
    s.write("busy/readme.txt", b"x");
    let mut busy = request(&s, &game, ALL);
    busy.out = s.path("busy");
    assert!(export(&busy).unwrap_err().contains("not empty"));
    let mut dots = request(&s, &game, ALL);
    dots.out = s.path("x/../game/data");
    assert!(export(&dots).is_err());
    let mut repo = request(&s, &game, ALL);
    repo.out = Path::new(env!("CARGO_MANIFEST_DIR")).join("exported-here");
    assert!(export(&repo).unwrap_err().contains("source checkout"));
    assert!(!repo.out.exists());
    // A worktree sits inside its main checkout: its own target\ is allowed.
    for dir in ["main", "main/.claude/worktrees/lane"] {
        s.write(&format!("{dir}/Cargo.toml"), b"");
        std::fs::create_dir_all(s.path(dir).join("crates")).unwrap();
    }
    let check =
        |rel: &str| sf_mod::original::dest::check(&s.path(rel), &s.path("mod"), Some(&game));
    assert!(check("main/.claude/worktrees/lane/target/out").is_ok());
    assert!(check("main/.claude/worktrees/lane/out").is_err());
    assert!(check("main/out").is_err());
    assert_eq!(files_under(&game), before, "the game folder is untouched");
}

#[test]
fn the_gamedata_part_writes_the_whole_database_with_only_the_edited_chunk_changed() {
    let s = Scratch::new("gamedata");
    let game = install(&s);
    manifest(&s, "mod", "demo", "");
    s.write(
        "mod/data/2024.json",
        br#"{"chunk":2024,"rows":[{"key":10,"fields":{"XP":777}},{"key":11,"fields":{"UnitID":11,"CreoID":5}}]}"#,
    );
    s.write(
        "mod/data/2037.json",
        br#"{"rows":[{"key":9,"fields":{"Race":9,"MonumentObject":777}}]}"#,
    );
    let parts = Parts {
        folder: true,
        convert: true,
        gamedata: true,
        stub: false,
    };
    let done = export(&request(&s, &game, parts)).unwrap();
    assert_eq!(done.written, ["data/GameData.cff"]);
    assert!(
        has(&done.notes, "D1", Level::Warning),
        "the sharing warning"
    );
    assert!(has(&done.notes, "F2", Level::Warning), "2037 is left out");

    let original = base_database();
    let bytes = std::fs::read(s.path("out/data/GameData.cff")).unwrap();
    let out = Database::parse(&bytes).unwrap();
    let base = Database::parse(&original).unwrap();
    assert_eq!(out.chunk_order, base.chunk_order);
    let units = out.table(2024).unwrap();
    assert_eq!(units.len(), 2);
    assert_eq!(units.records[0].u32("XP"), Some(777));
    assert_eq!(units.records[1].u16("UnitID"), Some(11));
    // Every byte of the first unit but its XP is the original's.
    let before = base.table(2024).unwrap().records[0].bytes();
    let changed = units.records[0]
        .bytes()
        .iter()
        .zip(before)
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(changed, 2, "777 is two bytes");
    for id in [2002u16, 2054, 2022] {
        assert_eq!(
            out.table(id).unwrap().raw_payload(),
            base.table(id).unwrap().raw_payload()
        );
    }
    assert_eq!(
        out.undecoded[0].payload,
        vec![9, 8, 7],
        "unknown bytes kept"
    );
    assert_eq!(
        std::fs::read(game.join("data/GameData.cff")).unwrap(),
        original,
        "the player's database is only read"
    );
    assert!(s.path("out").join(MARKER).is_file());
}

#[test]
fn a_broken_data_file_refuses_the_gamedata_part() {
    let s = Scratch::new("broken");
    let game = install(&s);
    manifest(&s, "mod", "demo", "");
    s.write("mod/data/2024.json", b"not json");
    let error = export(&request(&s, &game, ALL)).unwrap_err();
    assert!(error.contains("data/2024.json"), "{error}");
    assert!(!s.path("out").exists());
}

#[test]
fn the_stub_writes_the_job_registrations_and_the_building_json() {
    let s = Scratch::new("stub");
    let game = install(&s);
    manifest(&s, "mod", "demo", "");
    s.write(
        "mod/script/mod/spells.lua",
        br#"MyLine = 247
SFSF.Spells.Register(MyLine, { job = SFSF.Spells.GetJob(kGdSpellLinePain) })
Spells.Register(246, { job = 1 })
SFSF.Spells.Register(245, { on_type = function(c) end })
SFSF.Spells.Register(244, { job = pick() })
-- SFSF.Spells.Register(243, { job = 5 })
"#,
    );
    s.write(
        "mod/sfsf/demo/buildings/tower.json",
        br#"{"id":222,"resources":{"list":[{"type":"stone","amount":1},{"type":"wood","amount":1},{"type":"iron","amount":1},{"type":"food","amount":1},{"type":"aria","amount":1},{"type":"lenya","amount":1}]}}"#,
    );
    s.write("mod/sfsf/demo/buildings/big.json", br#"{"id":300}"#);
    s.write("mod/sfsf/other/buildings/x.json", br#"{"id":5}"#);
    let parts = Parts {
        folder: false,
        convert: false,
        gamedata: false,
        stub: true,
    };
    let done = export(&request(&s, &game, parts)).unwrap();
    assert_eq!(done.written, ["sfsf_stub/demo.cpp"]);
    let code = std::fs::read_to_string(s.path("out/sfsf_stub/demo.cpp")).unwrap();
    // Pain is job 14 in AddSpell's switch; job 14 has no initial key.
    assert!(
        code.contains("spell line 247 runs the original's job 14."),
        "{code}"
    );
    assert!(code.contains("spell_job = 14;"));
    assert!(code.contains("registerSpell(247)"));
    assert!(code.contains("linkTypeHandler(spell_246, &line_246_type_handler)"));
    // Job 1 clears the tick counter and the double-damage mark.
    assert!(code.contains("(SpellDataKey)0x12"));
    assert!(code.contains("(SpellDataKey)0x26"));
    assert!(code.contains("registerBuilding(222)"));
    assert!(code.contains("linkBuildingJSON(building_222, \"tower\")"));
    assert!(code.contains("createModInfo(\"demo\", \"1.2.0\", \"A \\\"B\\\"\""));
    assert!(!code.contains("243") && !code.contains("245") && !code.contains("300"));
    assert!(has(&done.notes, "L3", Level::Warning), "handlers by hand");
    assert!(has(&done.notes, "L2", Level::Warning));
    assert!(has(&done.notes, "B1", Level::Error), "id above 255");
    assert!(has(&done.notes, "B2", Level::Warning), "six resource lines");
}

#[test]
fn a_mod_without_registrations_writes_no_stub() {
    let s = Scratch::new("nostub");
    let game = install(&s);
    manifest(&s, "mod", "demo", "");
    let parts = Parts {
        folder: false,
        convert: false,
        gamedata: false,
        stub: true,
    };
    let done = export(&request(&s, &game, parts)).unwrap();
    assert!(done.written.is_empty());
    assert!(has(&done.notes, "L2", Level::Info));
    assert!(!s.path("out").exists());
}

#[test]
fn the_map_name_is_found_by_its_stem_and_never_guessed() {
    let mut maps = MapIndex::default();
    maps.add("map/Campaign/000_Greyfell.map");
    maps.add("map/campaign/000_greyfell.map");
    maps.add("map/a/twin.map");
    maps.add("map/b/twin.map");
    assert_eq!(
        original_map_path("maps/000_greyfell_EDITED.map", &maps).unwrap(),
        "map/Campaign/000_Greyfell.map"
    );
    assert!(original_map_path("maps/twin_edited.map", &maps)
        .unwrap_err()
        .contains("2 maps"));
    assert!(original_map_path("maps/none.map", &maps).is_err());
}

#[test]
fn the_check_names_the_row_of_every_rule() {
    let s = Scratch::new("check");
    let game = install(&s);
    manifest(
        &s,
        "mod",
        "demo",
        r#","options":[{"key":"hard","label":"Hard","kind":"bool","default":0}]"#,
    );
    // A new unit (placed by the map below), a spell line without a job, a new race with the hero
    // monument, another with a mod monument kind, and a chunk only a full database carries.
    s.write(
        "mod/data/2024.json",
        br#"{"rows":[{"key":2000,"fields":{"UnitID":2000}}]}"#,
    );
    s.write(
        "mod/data/2002.json",
        br#"{"rows":[{"key":5000,"fields":{"SpellID":5000,"SpellLine":242}},{"key":5001,"fields":{"SpellID":5001,"SpellLine":18}}]}"#,
    );
    s.write(
        "mod/data/2037.json",
        br#"{"rows":[{"key":7,"fields":{"Race":7,"MonumentObject":777}},{"key":8,"fields":{"Race":8,"MonumentObject":1024}}]}"#,
    );
    s.write(
        "mod/data/2025.json",
        br#"{"row_sets":[{"key":10,"rows":[]}]}"#,
    );
    s.write("mod/maps/000_Greyfell_edited.map", &map_with_unit(2000));
    s.write("mod/texture/a.ktx2", &ktx2());
    s.write("mod/sound/a.flac", b"x");
    s.write("mod/script/a.lua", b"--!lua55\nx = 1\n");
    s.write("mod/script/b.lua", b"SFSF.Spells.GetJob(1)\n");
    s.write(
        "mod/script/c.lua",
        b"-- Events.On is only a comment\nx = 'SFSF.'\n",
    );
    s.write("mod/script/d.lua", b"if Events then Events.On(1) end\n");
    s.write("mod/tuning.conf", b"a=1");
    s.write(
        "mod/sfsf/demo/buildings/b.json",
        br#"{"id":1,"collisions":[{},{},{},{},{},{}]}"#,
    );
    let base = Database::parse(&base_database()).unwrap();
    let maps = MapIndex::of_install(&game);
    let notes = check(
        &s.path("mod"),
        &Context {
            base: Some(&base),
            maps: Some(&maps),
        },
    )
    .unwrap();
    let line = |row: &str, subject: &str| {
        notes
            .iter()
            .find(|n| n.row == row && n.subject.contains(subject))
            .unwrap_or_else(|| panic!("no {row} for {subject}: {notes:#?}"))
    };
    assert_eq!(line("D2", "2025.json").level, Level::Warning);
    assert!(line("D2", "2037.json").message.contains("OpenForce's own"));
    assert!(!notes
        .iter()
        .any(|n| n.row == "D2" && n.subject.ends_with("2024.json")));
    let l1: Vec<&Note> = notes.iter().filter(|n| n.row == "L1").collect();
    assert_eq!(l1.len(), 1, "{l1:?}");
    assert!(l1[0].message.starts_with("line 242 has no job"));
    assert!(line("M2", "000_Greyfell_edited.map")
        .message
        .contains("map/Campaign/000_Greyfell.map"));
    assert!(line("M3", "000_Greyfell_edited.map")
        .message
        .contains("(3, 4) places unit 2000"));
    assert!(line("M4", "2037.json").message.contains("0x400"));
    assert!(line("F3", "2037.json").message.contains("race 7"));
    assert_eq!(notes.iter().filter(|n| n.row == "F1").count(), 2);
    line("A1", "a.ktx2");
    line("A3", "a.flac");
    line("S3", "a.lua");
    assert_eq!(line("S4", "b.lua").level, Level::Error);
    assert_eq!(line("S4", "d.lua").level, Level::Info);
    assert!(!notes.iter().any(|n| n.subject == "script/c.lua"));
    line("P4", "sfmod.json");
    line("P5", "tuning.conf");
    line("B2", "b.json");
    assert_eq!(notes[0].level, Level::Error, "errors first");
}

/// DOC-02: a mod that ships its own **delta `.cff`** gets the chunks the original's mod-database
/// loader never opens listed (the edit is silently lost there), and a chunk at another version
/// too; a file holding the player's whole chunk set is reported as the D1 replacement, not as a
/// delta full of losses.
#[test]
fn a_delta_database_lists_the_chunks_the_original_drops() {
    let s = Scratch::new("delta");
    manifest(&s, "mod", "demo", "");
    // 2050 objects: the mod loader never opens it. 2002 spells at version 2: it opens 2002 at 3.
    s.write(
        "mod/data/mydata.cff",
        &cff(&[
            (2050, 1, record(4, &[(0, 1)])),
            (2002, 2, record(76, &[(0, 1)])),
        ]),
    );
    let base = Database::parse(&base_database()).unwrap();
    let notes = check(
        &s.path("mod"),
        &Context {
            base: Some(&base),
            maps: None,
        },
    )
    .unwrap();
    let all: Vec<String> = notes
        .iter()
        .filter(|n| n.row == "D2")
        .map(|n| n.message.clone())
        .collect();
    assert!(
        all.iter()
            .any(|m| m.contains("2050") && m.contains("objects")),
        "the dropped chunk is named: {all:#?}"
    );
    assert!(
        all.iter()
            .any(|m| m.contains("2002") && m.contains("version 2")),
        "the wrong version is named: {all:#?}"
    );
    assert!(
        !all.iter()
            .any(|m| m.contains("2002") && m.contains("never opens it")),
        "2002 is opened, only at another version: {all:#?}"
    );

    // The same mod with the player's whole chunk set is a full database (D1), not a delta.
    let full = cff(&[
        (2002, 3, record(76, &[(0, 1)])),
        (2054, 5, record(75, &[(0, 1)])),
        (2022, 3, vec![0u8; 27]),
        (2024, 8, record(64, &[(0, 10)])),
        (9000, 1, vec![9, 8, 7]),
    ]);
    let s = Scratch::new("delta-full");
    manifest(&s, "mod", "demo", "");
    s.write("mod/data/GameData.cff", &full);
    let notes = check(
        &s.path("mod"),
        &Context {
            base: Some(&base),
            maps: None,
        },
    )
    .unwrap();
    assert!(
        notes
            .iter()
            .any(|n| n.row == "D1" && n.message.contains("a whole database")),
        "the whole database is classified: {:#?}",
        notes
            .iter()
            .map(|n| (&n.row, &n.message))
            .collect::<Vec<_>>()
    );
}

#[test]
fn the_check_without_a_database_says_which_rules_did_not_run() {
    let s = Scratch::new("nobase");
    manifest(&s, "mod", "demo", "");
    s.write(
        "mod/data/2002.json",
        br#"{"rows":[{"key":5000,"fields":{"SpellLine":242}}]}"#,
    );
    let notes = check(&s.path("mod"), &Context::default()).unwrap();
    assert!(notes.iter().any(|n| n.message.contains("did not run")));
    assert!(!notes.iter().any(|n| n.row == "L1"));
}

/// DATA-01-15's migration (round 25): a mod written before the race table moved still ships/// `data/2027.json`. OpenForce reads it as the legacy race table, and the check says what 2027 is
/// to the original - its 5-byte unit-action chunk - instead of the old "no loader reads it".
#[test]
fn a_legacy_2027_race_table_is_read_and_explained() {
    let s = Scratch::new("legacy2027");
    manifest(&s, "mod", "demo", "");
    s.write(
        "mod/data/2027.json",
        br#"{"rows":[{"key":7,"fields":{"Race":7,"MonumentObject":777}},{"key":8,"fields":{"Race":8,"MonumentObject":1024}}]}"#,
    );
    let base = Database::parse(&base_database()).unwrap();
    let notes = check(
        &s.path("mod"),
        &Context {
            base: Some(&base),
            maps: None,
        },
    )
    .unwrap();
    let d2 = notes
        .iter()
        .find(|n| n.row == "D2" && n.subject == "data/2027.json")
        .unwrap_or_else(|| panic!("no D2 for 2027: {notes:#?}"));
    assert!(
        d2.message.contains("unit-action"),
        "the clash is named: {}",
        d2.message
    );
    // The rows are still read: the race rules run on the legacy table too.
    assert!(notes
        .iter()
        .any(|n| n.row == "M4" && n.subject == "data/2027.json" && n.message.contains("0x400")));
    assert!(notes
        .iter()
        .any(|n| n.row == "F3" && n.subject == "data/2027.json" && n.message.contains("race 7")));
}
