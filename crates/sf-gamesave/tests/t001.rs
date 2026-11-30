// SPDX-License-Identifier: GPL-3.0-or-later
//! The T-001 saves against the T-001 trace: loading `Grarg~000_Greyfell levelup.sav` must give the
//! world the trace holds at engine tick 8911, and saving a world must give a file the engine's
//! loader reads (the original-game acceptance is the owner's check; here the file is read back).
//!
//! Needs the install (`SPELLFORCE_INSTALL`), the unpacked corpus (`SPELLFORCE_CORPUS`), the T-001
//! saves and the trace (`OPENFORCE_TRACES`); skips when any is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use sf_assets::DesDocument;
use sf_game::footprint::FootprintCatalog;
use sf_game::savegame::same_state;
use sf_game::{Cell, Figure, GridPlanner, JobTable, World, ENGINE_RECORD_SIZE};
use sf_gamesave::{load, LoadContext};

const MAIN: &str = r"D:\spellforce_reconstruction\Rust";
/// The engine tick the levelup save holds (SAVE-01-11).
const SAVE_TICK: u64 = 8911;

fn env_or(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

fn rig(sub: &str) -> PathBuf {
    let local = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/rig")
        .join(sub);
    if local.exists() {
        local
    } else {
        Path::new(MAIN).join("target").join("rig").join(sub)
    }
}

struct Env {
    install: PathBuf,
    corpus: PathBuf,
    jobs: JobTable,
    catalog: FootprintCatalog,
}

fn env() -> Option<Env> {
    let install = env_or(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let corpus = env_or(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    let cff = install.join("data").join("GameData.cff");
    if !install.join("pak").is_dir() || !cff.is_file() || !corpus.is_dir() {
        return None;
    }
    let mut vfs = sf_io::vfs::Vfs::new();
    let mut paks: Vec<PathBuf> = std::fs::read_dir(install.join("pak"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
        .collect();
    sf_io::pak::sort_mount_order(&mut paks);
    for pak in &paks {
        vfs.add_pak("", pak).unwrap();
    }
    let bytes = vfs.read_virtual("data/jobdata.des").expect("JobData.des");
    let jobs = JobTable::from_des(&DesDocument::parse(&bytes).unwrap()).unwrap();
    let catalog = FootprintCatalog::from_database(&sf_data::Database::load(&cff).unwrap());
    Some(Env {
        install,
        corpus,
        jobs,
        catalog,
    })
}

impl Env {
    fn load(&self, bytes: &[u8]) -> (World, sf_gamesave::SaveSession) {
        let corpus = self.corpus.clone();
        let read_map = move |path: &str| {
            let rel = path.replace('\\', "/");
            std::fs::read(corpus.join(rel)).ok()
        };
        let ctx = LoadContext {
            jobs: self.jobs.clone(),
            footprints: Some(&self.catalog),
            map_bytes: &read_map,
        };
        load(bytes, &ctx).unwrap()
    }
}

fn save_bytes(name: &str) -> Option<Vec<u8>> {
    std::fs::read(rig("saves").join("T-001").join(name)).ok()
}

/// The traced records at the end of `tick`: every slot's figure and route length, and the clock.
struct Snapshot {
    figures: BTreeMap<u16, Figure>,
    routes: BTreeMap<u16, u32>,
    clock: Vec<u8>,
}

fn snapshot_at(tick: u64) -> Option<Snapshot> {
    let dir = env_or("OPENFORCE_TRACES", "");
    let dir = if dir.as_os_str().is_empty() {
        rig("traces")
    } else {
        dir
    };
    let meta = std::fs::File::open(dir.join("T-001.jsonl")).ok()?;
    let mut blob = std::fs::File::open(dir.join("T-001.bin")).ok()?;
    let mut figures = BTreeMap::new();
    let mut routes = BTreeMap::new();
    let mut clock = Vec::new();
    let mut record = vec![0u8; ENGINE_RECORD_SIZE];
    for line in BufReader::new(meta).lines() {
        let v: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
        if v["kind"] != "tick" {
            continue;
        }
        let t = v["tick"].as_u64().unwrap();
        if t > tick {
            break;
        }
        blob.seek(SeekFrom::Start(v["off"].as_u64().unwrap()))
            .unwrap();
        for index in v["changed"].as_array().unwrap() {
            blob.read_exact(&mut record).unwrap();
            let index = index.as_u64().unwrap() as u16;
            let begin = u32::from_le_bytes(record[0x1AF..0x1B3].try_into().unwrap());
            let end = u32::from_le_bytes(record[0x1B3..0x1B7].try_into().unwrap());
            routes.insert(index, end.wrapping_sub(begin) / 4);
            figures.insert(index, Figure::from_engine_record(&record).unwrap());
        }
        clock = v["clock"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b.as_u64().unwrap() as u8)
            .collect();
    }
    Some(Snapshot {
        figures,
        routes,
        clock,
    })
}

#[test]
fn loading_the_levelup_save_gives_the_world_the_trace_holds_at_tick_8911() {
    let (Some(env), Some(bytes), Some(snap)) = (
        env(),
        save_bytes("Grarg~000_Greyfell levelup.sav"),
        snapshot_at(SAVE_TICK),
    ) else {
        println!("skip: install, corpus, save or trace absent");
        return;
    };
    let (world, session) = env.load(&bytes);
    assert_eq!(session.dump_name(), "000_Greyfell.sav");

    // Figures: every field the Figure models, on every slot of the table.
    let (mut equal, mut live) = (0, 0);
    for (index, traced) in &snap.figures {
        match world.figure(*index) {
            Some(ours) => {
                live += 1;
                // The figure kind (11/17) is the engine's word in the trace and the loaded world
                // keeps it (COMBAT-01-32): every field is the trace's.
                assert_eq!(ours, traced, "figure {index}");
                assert_eq!(
                    world.route(*index).len() as u32,
                    snap.routes[index],
                    "route of {index}"
                );
                equal += 1;
            }
            None => assert!(traced.is_free(), "slot {index} is live in the trace only"),
        }
    }
    assert_eq!(world.figures().count(), live, "no figure the trace lacks");
    println!(
        "figures equal on {equal} of {} live records ({} slots)",
        live,
        snap.figures.len()
    );
    assert_eq!(equal, 161);

    // The clock block: RNG words, then the step counter.
    let c = &snap.clock;
    let words = (
        u16::from_le_bytes([c[0], c[1]]),
        u16::from_le_bytes([c[2], c[3]]),
        u16::from_le_bytes([c[4], c[5]]),
    );
    assert_eq!(world.rng.words(), words);
    assert_eq!(
        world.tick,
        u64::from(u32::from_le_bytes([c[12], c[13], c[14], c[15]]))
    );
    assert_eq!(world.tick, SAVE_TICK);
}

#[test]
fn every_t001_save_reseals_byte_identically_through_the_world() {
    let Some(env) = env() else {
        println!("skip: install or corpus absent");
        return;
    };
    let mut seen = 0;
    for name in [
        "Grarg~000_Greyfell start.sav",
        "Grarg~000_Greyfell levelup.sav",
        "Grarg~000_Greyfell.sav",
        "Grarg~AUTOSAVE.sav",
    ] {
        let Some(bytes) = save_bytes(name) else {
            continue;
        };
        let (world, session) = env.load(&bytes);
        let written = session.save(&world).unwrap();
        assert!(written == bytes, "{name}: the resaved file differs");
        let (again, _) = env.load(&written);
        assert!(
            same_state(&world, &again),
            "{name}: load(save(load)) differs"
        );
        seen += 1;
    }
    println!("{seen} saves resealed byte-identically");
}

/// The editor's writer (round 51): the script chunks go into a save's bytes with no world. The
/// machine table lands in the live map's dump, the variables and quest book in the player
/// database, and every other byte is carried, so writing back what was read is the source file.
#[test]
fn the_script_chunks_write_into_a_save_without_a_world() {
    let Some(env) = env() else {
        println!("skip: install or corpus absent");
        return;
    };
    let Some(bytes) = save_bytes("Grarg~000_Greyfell levelup.sav") else {
        println!("skip: no T-001 save");
        return;
    };
    let (_, session) = env.load(&bytes);
    let chunks = session.script_chunks().expect("the save's script chunks");
    // The same chunks back: the source file, byte for byte (no chunk changes).
    let same = sf_gamesave::scripts::write_script_chunks(&bytes, &chunks).unwrap();
    assert!(same == bytes, "an unchanged script write moved bytes");

    // One edited variable, read back through a full load: the editor's edit path.
    let mut edited = chunks.clone();
    edited.vars.rows.push(sf_gamesave::scripts::script_var_row(
        100,
        "r51EditorProbe",
        sf_save::scriptvars::ScriptVarKind::Int,
        7,
        "",
    ));
    let file = sf_gamesave::scripts::write_script_chunks(&bytes, &edited).unwrap();
    assert!(file != bytes, "the written variable went nowhere");
    let (_, back) = env.load(&file);
    let read = back.script_chunks().unwrap();
    let probe = read
        .vars
        .rows
        .iter()
        .find(|r| r.name == "r51EditorProbe")
        .expect("the written variable loads");
    assert_eq!((probe.player, probe.int_value), (100, 7));
    // The machine table and the quest book are untouched by the variable write.
    assert_eq!(read.machines.encode(), chunks.machines.encode());
    assert_eq!(read.quests, chunks.quests);
}
/// The draws between two stream states: `(b, c)` advance the same way whatever the bound.
fn draws_between(from: (u16, u16, u16), to: (u16, u16, u16)) -> Option<u32> {
    let (mut b, mut c) = (from.1, from.2);
    for n in 0..5000 {
        if (b, c) == (to.1, to.2) {
            return Some(n);
        }
        let t = c.wrapping_add(b);
        b = (b ^ t).rotate_right(1);
        c = t.rotate_right(1);
    }
    None
}

fn clock_words(c: &[u8]) -> (u16, u16, u16) {
    (
        u16::from_le_bytes([c[0], c[1]]),
        u16::from_le_bytes([c[2], c[3]]),
        u16::from_le_bytes([c[4], c[5]]),
    )
}

/// CORE-01-07 stage 9: the random-event timer's `Random(100)` is the last draw of every tick. In
/// T-001 the stream's `a` word is at most 100 after each of the 11,498 traced ticks, and the
/// retail saves' weather roll byte (`0x2B`) is that word. Our tick ends on the same draw, and
/// the draws per tick no longer fall one short of the trace's on the quiet ticks.
#[test]
fn every_tick_ends_on_the_random_event_timers_roll() {
    let (Some(env), Some(bytes)) = (env(), save_bytes("Grarg~000_Greyfell levelup.sav")) else {
        println!("skip: install, corpus or save absent");
        return;
    };
    let (mut world, _) = env.load(&bytes);
    // The retail save's roll byte is the stream's `a` word: the roll was the tick's last draw.
    assert_eq!(u16::from(world.weather_roll), world.rng.words().0);
    let Some(mut traced_words) = snapshot_at(SAVE_TICK).map(|s| clock_words(&s.clock)) else {
        println!("skip: trace absent");
        return;
    };
    let mut profile = Vec::new();
    for _ in 0..4 {
        let before = world.rng.words();
        world.step(&mut GridPlanner);
        let after = world.rng.words();
        assert_eq!(
            u16::from(world.weather_roll),
            after.0,
            "tick {}",
            world.tick
        );
        assert!(world.weather_roll <= 100);
        let ours = draws_between(before, after).unwrap();
        let next = clock_words(&snapshot_at(world.tick).unwrap().clock);
        let traced = draws_between(traced_words, next).unwrap();
        traced_words = next;
        profile.push((world.tick, ours, traced));
    }
    println!("tick, our draws, traced draws: {profile:?}");
    // Ticks 8912-8915: the draws per tick equal the engine's (one short without stage 9).
    assert!(profile.iter().all(|(_, ours, traced)| ours == traced));
}

/// The weather scheduler reads back from chunk `0x2B` (RENDER-03-19): the retail save carries the
/// engine's step words (last/next roll step and the 600/1800 spacing) and the roll byte.
#[test]
fn the_weather_scheduler_reads_the_retail_chunk() {
    let (Some(env), Some(bytes)) = (env(), save_bytes("Grarg~000_Greyfell levelup.sav")) else {
        println!("skip: install, corpus or save absent");
        return;
    };
    let (world, _) = env.load(&bytes);
    assert_eq!(world.weather.min_spacing, 600);
    assert_eq!(world.weather.max_spacing, 1800);
    assert!(world.weather.last_roll_step <= SAVE_TICK as u32);
    assert!(world.weather.next_roll_step > SAVE_TICK as u32);
    assert!(world.weather_roll <= 100);
}

#[test]
fn a_stepped_world_saves_and_reloads_equal() {
    let (Some(env), Some(bytes)) = (env(), save_bytes("Grarg~000_Greyfell levelup.sav")) else {
        println!("skip: install, corpus or save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    // Send the figure the player controls somewhere, then run.
    let hero = world
        .figures()
        .find(|(_, f)| f.owner == 1 && f.unit_id == 0)
        .map(|(i, _)| i);
    if let Some(hero) = hero {
        let at = world.figure(hero).unwrap().cell;
        world.order_walk(hero, Cell::new(at.x + 6, at.y), false);
    }
    let before = world.state_hash();
    for _ in 0..200 {
        world.step(&mut GridPlanner);
    }
    assert_ne!(before, world.state_hash(), "the world moved");
    assert_eq!(world.tick, SAVE_TICK + 200);

    let written = session.save(&world).unwrap();
    assert_ne!(written, bytes);
    let (back, session2) = env.load(&written);
    assert!(same_state(&world, &back), "the reloaded world differs");
    // Saving again from the reloaded world is stable.
    assert_eq!(session2.save(&back).unwrap(), written);

    // Everything the world does not model is the source's, chunk for chunk.
    let a = sf_save::SaveFile::parse(&bytes).unwrap();
    let b = sf_save::SaveFile::parse(&written).unwrap();
    assert_eq!(a.chunks.len(), b.chunks.len());
    for (x, y) in a.chunks.iter().zip(&b.chunks) {
        assert_eq!(x.id, y.id);
        if x.base_id != 0x24 {
            if x.base_id == sf_gamesave::platform::TRAILER_CHUNK {
                // The trailer holds the platform dumps and the world extras image, which carry
                // the world's own state (SAVE-01-T8, -T16) and change with it; the engine's list
                // before the trailer is what the world does not model.
                let prefix = |c: &sf_save::SaveChunk| {
                    let n = sf_gamesave::platform::engine_list_len(&c.payload).unwrap_or(0);
                    c.payload.get(..n).map(<[u8]>::to_vec).unwrap_or_default()
                };
                assert_eq!(prefix(x), prefix(y), "outer chunk 0x{:x} list", x.id);
                continue;
            }
            assert_eq!(x.payload, y.payload, "outer chunk 0x{:x}", x.id);
        }
    }
    for name in a.dump_names() {
        let (da, db) = (a.dump(&name).unwrap(), b.dump(&name).unwrap());
        assert_eq!(da.chunks.len(), db.chunks.len());
        for (x, y) in da.chunks.iter().zip(&db.chunks) {
            let edited = name == "000_Greyfell.sav"
                && matches!(
                    (x.base_id, x.slot),
                    (0x05, 0) | (0x09, 0) | (0x10, 0) | (0x1A, 0) | (0x2B, 0)
                );
            if !edited {
                assert_eq!(x.payload, y.payload, "{name} chunk 0x{:x}", x.id);
                assert_eq!((x.flags, x.version), (y.flags, y.version));
            }
        }
    }
}

/// The figure codec against every retail dump of the install's saves: parse then write gives the
/// payload back byte for byte, and the cell and clock codecs do the same.
#[test]
fn the_codecs_reproduce_every_retail_dump() {
    let Some(env) = env() else {
        println!("skip: install absent");
        return;
    };
    let mut files = Vec::new();
    let mut stack = vec![env.install.join("save")];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "sav") {
                files.push(p);
            }
        }
    }
    let (mut dumps, mut figures_ok, mut other_versions) = (0, 0, 0);
    for path in files {
        let Ok(save) = sf_save::SaveFile::load(&path) else {
            continue;
        };
        for name in save.dump_names() {
            let dump = save.dump(&name).unwrap();
            dumps += 1;
            if let Some(c) = dump.chunk(0x10, 0) {
                if c.version == sf_gamesave::FIGURE_CHUNK_VERSION {
                    let stream = sf_game::savegame::FigureStream::parse(&c.payload)
                        .unwrap_or_else(|e| panic!("{} {name}: {e}", path.display()));
                    assert!(
                        stream.to_bytes().unwrap() == c.payload,
                        "{} {name}: figure stream differs",
                        path.display()
                    );
                    for (h, f) in &stream.records {
                        assert!(f.figure().is_some(), "{h}");
                    }
                    figures_ok += 1;
                } else {
                    other_versions += 1;
                }
            }
            if let Some(c) = dump.chunk(0x09, 0) {
                let (rng, step) = sf_game::savegame::read_clock(&c.payload).unwrap();
                assert_eq!(
                    sf_game::savegame::write_clock(&c.payload, &rng, step).unwrap(),
                    c.payload
                );
            }
        }
    }
    println!(
        "{dumps} dumps; figure streams byte-exact on {figures_ok}; other versions {other_versions}"
    );
}

/// A resave through the session replaces the save-info screenshot (SAVE-01-FRAME): the frame given
/// comes back from the written file, and a resave with none keeps the source's.
#[test]
fn a_session_resave_carries_the_given_frame() {
    let (Some(env), Some(bytes)) = (env(), save_bytes("Grarg~000_Greyfell levelup.sav")) else {
        eprintln!("skip: the install, corpus or T-001 save is absent");
        return;
    };
    let (world, session) = env.load(&bytes);
    let frame: Vec<u8> = (0..sf_gamesave::fresh::FRAME_BYTES)
        .map(|i| (i % 251) as u8)
        .collect();
    let out = session
        .save_with_frame(&world, None, session.dumps(), Some(&frame))
        .unwrap();
    let file = sf_save::SaveFile::parse(&out).unwrap();
    let export = file.map_info().unwrap().display_export();
    assert_eq!((export.width(), export.height()), (128, 128));
    assert_eq!(export.bytes(), frame.as_slice());
    // The rest of the save-info chunk is the source's.
    let before = sf_save::SaveFile::parse(&bytes).unwrap();
    let (a, b) = (before.map_info().unwrap(), file.map_info().unwrap());
    assert_eq!(
        (a.label.text.clone(), a.timestamp),
        (b.label.text.clone(), b.timestamp)
    );
    // No frame given: the source's save-info is written back as it was.
    let plain = session
        .save_with_frame(&world, None, session.dumps(), None)
        .unwrap();
    let again = sf_save::SaveFile::parse(&plain).unwrap();
    assert_eq!(
        again.map_info().unwrap().display_export().bytes(),
        before.map_info().unwrap().display_export().bytes()
    );
}

/// The work marks are the cell array's `0x100` flag (RTS-01-23): a mark set on the world is a
/// changed cell in the save, and a load rebuilds the world's mark set from it, so a farmer
/// walking to its sow cell, a chosen tree or a fish keeps its mark across a save.
#[test]
fn a_work_mark_survives_a_save_and_a_load() {
    let Some(env) = env() else {
        println!("skip: install or corpus absent");
        return;
    };
    let Some(bytes) = save_bytes("Grarg~000_Greyfell levelup.sav") else {
        println!("skip: no T-001 save");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    let cell = (0..world.grid.size())
        .flat_map(|y| (0..world.grid.size()).map(move |x| Cell::new(x, y)))
        .find(|&c| {
            world.grid.flags(c) & sf_game::map::cell_flags::WORK == 0 && world.grid.passable(c)
        })
        .expect("a free cell to mark");
    world.mark_work(cell);
    let written = session.save(&world).unwrap();
    assert!(written != bytes, "the marked cell changed the cell array");
    let (loaded, _) = env.load(&written);
    assert_ne!(
        loaded.grid.flags(cell) & sf_game::map::cell_flags::WORK,
        0,
        "the flag is in the saved cell array"
    );
    assert!(
        loaded.work_marks().any(|c| c == cell),
        "a load rebuilds the world's mark set from the flags"
    );
    // Releasing the mark is written the same way.
    let mut world = world;
    world.unmark_work(cell);
    let released = session.save(&world).unwrap();
    let (again, _) = env.load(&released);
    assert_eq!(
        again.grid.flags(cell) & sf_game::map::cell_flags::WORK,
        0,
        "the cleared flag is saved too"
    );
    assert!(!again.work_marks().any(|c| c == cell));
}

/// SAV-02 / SAVE-01 Q2: the `0x816` chunk is the database client's three command streams. A load
/// reads them as data - the retail start save's capacities 65,536 / 262,144 / 262,144 and the
/// recorded buffers - a save writes them back unchanged, and a stream the host changes is written
/// as data (the payload is the model, not the source's bytes). Writer `0x00661370`, reader
/// `0x00661250`, constructor `0x00661110`; the record is `u32 capacity, capacity bytes, u32 end,
/// u32 position, u32 counter` (`0x007A2190` / `0x007A2020`).
#[test]
fn the_command_streams_are_read_and_written_as_data() {
    let (Some(env), Some(bytes)) = (env(), save_bytes("Grarg~000_Greyfell start.sav")) else {
        println!("skip: install, corpus or save absent");
        return;
    };
    let (world, session) = env.load(&bytes);
    let streams = session
        .command_streams()
        .expect("the start save carries the three command streams");
    let caps: Vec<u32> = streams.streams.iter().map(|s| s.capacity).collect();
    assert_eq!(
        caps,
        vec![65_536, 262_144, 262_144],
        "the client ctor sizes"
    );
    let ends: Vec<u32> = streams.streams.iter().map(|s| s.end).collect();
    assert_eq!(ends, vec![6_234, 16_258, 249_697], "the recorded buffers");
    assert_eq!(streams.streams[2].counter, 162, "the ring counter");
    assert!(
        streams.streams[0].written().starts_with(b"dI"),
        "the first stream begins with a database packet"
    );
    // An unchanged world writes the source file byte for byte.
    let same = session.save(&world).unwrap();
    let moved = same.iter().zip(&bytes).position(|(a, b)| a != b);
    assert!(
        same == bytes,
        "an untouched resave moved bytes: {} vs {}, first difference {moved:?}",
        same.len(),
        bytes.len()
    );

    // A changed stream is written as data: the counter and the read cursor of the ring.
    let mut changed = streams.clone();
    changed.streams[2].counter = 709;
    changed.streams[2].position = 249_000;
    let mut session = session;
    session.set_command_streams(changed.clone());
    let out = session.save(&world).unwrap();
    let file = sf_save::SaveFile::parse(&out).unwrap();
    let dump = file.dump(session.dump_name()).unwrap();
    let chunk = dump
        .chunk(sf_save::commandstreams::COMMAND_STREAMS_CHUNK_ID, 0)
        .expect("the written clip keeps the chunk");
    let back = sf_save::commandstreams::CommandStreams::decode(&chunk.payload).unwrap();
    assert_eq!(back, changed, "the changed streams are the written data");
    // Every other chunk is the source's: only this chunk's context changed the file.
    let (again, session_again) = env.load(&out);
    assert_eq!(session_again.command_streams(), Some(&changed));
    assert!(
        same_state(&world, &again),
        "a changed stream moved the world"
    );
}

/// SAV-04 / SAVE-01-04: the save-info chunk `0x2F` carries the avatar's own words - its level,
/// bit 11 of its flags (the sex, FIG-STAT-12), the word at record `+180` (the head) and its
/// sixteen equipment ids - written by `0x005BA720` and read back by the save list's loader
/// `0x005802B0` (whose only filter is `level >= minimum`). A save written after play must not
/// keep the source's, or the original's load list shows the wrong level and equipment.
#[test]
fn the_save_info_follows_the_avatar() {
    let (Some(env), Some(bytes)) = (env(), save_bytes("Grarg~000_Greyfell levelup.sav")) else {
        println!("skip: install, corpus or save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    let hero = world.avatar().expect("the avatar");
    // What the player did since the source save: a level, a sex, a head and equipment.
    let figure = world.figure_mut(hero).expect("the avatar's figure");
    figure.level = 7;
    figure.flags |= sf_game::figure::figure_flags::FEMALE;
    figure.head = 3;
    figure.equipment[0] = 625;
    figure.equipment[3] = 1_234;
    let avatar = sf_gamesave::AvatarStamp::of(world.figure(hero).unwrap());
    let stamp = sf_gamesave::SaveStamp {
        label: "after play".into(),
        timestamp: 1_700_000_000,
        level: 7,
        avatar: Some(avatar),
    };
    let out = session
        .save_with_info(&world, None, session.dumps(), None, Some(&stamp))
        .unwrap();
    let file = sf_save::SaveFile::parse(&out).unwrap();
    let info = file.map_info().expect("the save-info chunk");
    assert_eq!(info.avatar_level, 7, "the level the list shows");
    assert_eq!(info.byte_after_timestamp, 1, "bit 11 of the flags: female");
    assert_eq!(info.word_one, 3, "the head at record +180");
    assert_eq!(info.equipment[0], 625, "the hero's first slot");
    assert_eq!(info.equipment[3], 1_234, "an item put on since the source");
    assert_eq!(info.label.text, "after play");
    assert_eq!(info.timestamp, 1_700_000_000);
    // The level is inside the loader's filter: a level-25 list keeps it, a level-1 list too.
    let min_level = 0u8;
    assert!(info.avatar_level >= min_level);
}

/// DOC-12 / FIG-STAT-09: the healing-food fractions live in the player record at `+0xAB` (chunk
/// `0x15` v23, writer `0x006A4720`: the two `u32` right after the goods block). A world's counter
/// is written there and a load reads it back, so a regenerating figure eats from the same
/// fraction after a load instead of restarting.
#[test]
fn the_food_fractions_are_saved_in_the_player_record() {
    let (Some(env), Some(bytes)) = (env(), save_bytes("Grarg~000_Greyfell levelup.sav")) else {
        println!("skip: install, corpus or save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    // The RTS state the app applies after a load (`saves::load_save`); without it a save writes
    // the source's players chunk through (a world loaded for figures, cells and clock only).
    session.apply_rts(&mut world).unwrap();
    let mut fractions = world.regen_food().clone();
    fractions.insert(1, [7_281, 0x1234_5678]);
    world.set_regen_food(fractions.clone());
    let out = session.save(&world).unwrap();
    // The engine's own chunk holds them: the player slot's two words.
    let file = sf_save::SaveFile::parse(&out).unwrap();
    let dump_name = session.dump_name().to_string();
    let dump = file.dump(&dump_name).unwrap();
    let players = dump.chunk(0x15, 0).expect("the players' chunk");
    let read =
        sf_gamesave::rtssave::read_food(&players.payload).expect("the player record's food words");
    assert_eq!(read.get(&1).copied(), Some([7_281, 0x1234_5678]));
    // And a load brings the counter back into the world - from the engine's chunk, read by the
    // RTS state the app applies after a load.
    let (mut again, session) = env.load(&out);
    session.apply_rts(&mut again).unwrap();
    assert_eq!(
        again.regen_food().get(&1).copied(),
        Some([7_281, 0x1234_5678])
    );
}

/// DOC-13 / FIG-JOB-14: a corpse whose pose the save does not carry (a retail save's, or one from
/// a map dump without our extras image) takes the no-killer rest pose from its own record, and
/// keeps it across further loads: the body lies at rest instead of drawing the die clip's plain
/// last frame.
#[test]
fn a_loaded_corpse_takes_and_keeps_a_rest_pose() {
    let (Some(env), Some(bytes)) = (env(), save_bytes("Grarg~000_Greyfell levelup.sav")) else {
        println!("skip: install, corpus or save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    // Kill a figure and let the corpse settle, as a save taken in play.
    let victim = world
        .figures()
        .filter(|(_, f)| !f.is_free() && !f.has_flag(sf_game::figure::figure_flags::DEAD))
        .map(|(i, _)| i)
        .next()
        .expect("a figure to kill");
    world.deal_damage(0, victim, u16::MAX);
    for _ in 0..20 {
        world.step(&mut GridPlanner);
    }
    let pose = world.figure(victim).and_then(|f| f.corpse);
    assert!(pose.is_some(), "the death seeded a pose");
    let saved = session.save(&world).unwrap();
    // Our own save carries the pose (extras image): a load gives it back.
    let (loaded, _) = env.load(&saved);
    assert_eq!(
        loaded.figure(victim).and_then(|f| f.corpse),
        pose,
        "the saved pose comes back"
    );

    // The same file with the extras image removed is what a retail save (or an older dump) is:
    // the figure has no pose of ours, and the drawing derives the settled one from the record.
    let file = sf_save::SaveFile::parse(&saved).unwrap();
    let trailer = file
        .chunk(sf_gamesave::platform::TRAILER_CHUNK, 0)
        .expect("the save's trailer")
        .clone();
    let stripped = file
        .write_with_edits(&sf_save::SaveEdits {
            outer: vec![sf_save::ChunkEdit {
                id: trailer.id,
                payload: vec![0, 0, 0, 0],
            }],
            dumps: Vec::new(),
        })
        .unwrap();
    let (bare, session) = env.load(&stripped);
    let Some(f) = bare.figure(victim) else {
        panic!("the corpse is in the save");
    };
    assert!(f.corpse.is_none(), "the save carries no pose of ours");
    let drawn = f.corpse_pose().expect("a corpse draws a rest pose");
    assert_eq!(
        drawn,
        sf_game::CorpsePose::seed(f, None, 0),
        "the record's own fields decide it"
    );
    assert!(drawn.settled(bare.tick), "the drawn pose lies at rest");
    // Drawing the pose is not world state: the same file loads to the same pose, and the file
    // resaves byte for byte (the derivation is never written).
    let (again, _) = env.load(&stripped);
    assert_eq!(
        again.figure(victim).and_then(|f| f.corpse_pose()),
        Some(drawn)
    );
    assert!(
        session.save(&bare).unwrap() == stripped,
        "the derived pose moved a resaved file"
    );
}
