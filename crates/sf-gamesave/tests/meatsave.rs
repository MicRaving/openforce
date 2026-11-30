// SPDX-License-Identifier: GPL-3.0-or-later
//! A corpse's meat left survives a save (SAVE-01-T54): the engine keeps it in the corpse figure's
//! x-data packet, key `0x32` (RTS-01-19: the death grant 0x006FF7E3 writes the unit's
//! `MeatAmount`, every cut takes 10 off, and the collector's search 0x006E8290 reads it). Before
//! this the value had no carrier at all, so a partially cut corpse came back with its unit's full
//! amount and a used-up one (0) came back as a fresh source of meat.
//!
//! Needs the install (`SPELLFORCE_INSTALL`), the corpus and the T-001 saves; skips when any is
//! absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sf_assets::DesDocument;
use sf_game::figure::figure_flags;
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::RtsCatalog;
use sf_game::{GridPlanner, JobTable, World};
use sf_gamesave::{load, LoadContext, SaveSession};

/// The T-001 chunk-id of the figure table and of the resource data (`SAVE-01-11`, `-13`).
const CHUNK_FIGURES: u16 = 0x10;
const CHUNK_XDATA: u16 = 0x18;
/// The x-data key of a corpse's meat left (RTS-01-19).
const MEAT_KEY: u8 = 0x32;
/// The pack's copy of the T-001 saves, when the lane's own target holds one.
const MAIN: &str = r"D:\spellforce_reconstruction\Rust";
const SAVES: [&str; 4] = [
    "Grarg~000_Greyfell start.sav",
    "Grarg~000_Greyfell levelup.sav",
    "Grarg~000_Greyfell.sav",
    "Grarg~AUTOSAVE.sav",
];

fn env_or(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

fn save(name: &str) -> Option<Vec<u8>> {
    let local = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/rig/saves/T-001");
    let dir = if local.exists() {
        local
    } else {
        Path::new(MAIN).join("target/rig/saves/T-001")
    };
    std::fs::read(dir.join(name)).ok()
}

struct Env {
    corpus: PathBuf,
    jobs: JobTable,
    footprints: Arc<FootprintCatalog>,
    rts: Arc<RtsCatalog>,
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
    let db = sf_data::Database::load(&cff).unwrap();
    let footprints = Arc::new(FootprintCatalog::from_database(&db));
    let rts = Arc::new(RtsCatalog::from_database(&db));
    Some(Env {
        corpus,
        jobs,
        footprints,
        rts,
    })
}

impl Env {
    /// The app's own load path: `load` (the map, the dump's overlay, the figures), then the RTS
    /// state the map builds and the save's own RTS chunks (`saves::load_save`).
    fn load(&self, bytes: &[u8]) -> (World, SaveSession) {
        let corpus = self.corpus.clone();
        let read_map = move |path: &str| {
            let rel = path.replace('\\', "/");
            std::fs::read(corpus.join(rel)).ok()
        };
        let ctx = LoadContext {
            jobs: self.jobs.clone(),
            footprints: Some(&self.footprints),
            map_bytes: &read_map,
        };
        let (mut world, session) = load(bytes, &ctx).unwrap();
        let rel = session.map_path().replace('\\', "/");
        if let Ok(doc) = sf_map::MapDocument::load(&self.corpus.join(rel)) {
            world.init_rts(&doc, Some(self.rts.clone()), Some(self.footprints.clone()));
            session.apply_rts(&mut world).unwrap();
        }
        (world, session)
    }
}

fn dump_of(bytes: &[u8]) -> sf_save::Dump {
    let file = sf_save::SaveFile::parse(bytes).unwrap();
    let name = file
        .dump_names()
        .into_iter()
        .find(|n| n.to_ascii_lowercase().contains("greyfell"))
        .unwrap();
    file.dump(&name).unwrap()
}

/// The meat the written dump's x-data holds for every figure: the packet its current job names
/// (`+26`) read for key `0x32`. The independent side of the loader's own read.
fn packet_meat(dump: &sf_save::Dump) -> BTreeMap<u16, u16> {
    let Some(x) = dump.chunk(CHUNK_XDATA, 0).filter(|c| c.version == 3) else {
        return BTreeMap::new();
    };
    let mut packets: BTreeMap<u16, &[u8]> = BTreeMap::new();
    let mut at = 2usize;
    while at + 34 <= x.payload.len() {
        let id = u16::from_le_bytes([x.payload[at], x.payload[at + 1]]);
        packets.insert(id, &x.payload[at + 2..at + 34]);
        at += 34;
    }
    let stream =
        sf_game::savegame::FigureStream::parse(&dump.chunk(CHUNK_FIGURES, 0).unwrap().payload)
            .unwrap();
    let mut out = BTreeMap::new();
    for (figure, saved) in &stream.records {
        let key = u16::from_le_bytes([saved.image[521 + 26], saved.image[521 + 27]]);
        let Some(p) = packets.get(&key) else {
            continue;
        };
        for k in 0..6 {
            if p[4 + k] == MEAT_KEY {
                out.insert(*figure, u16::from_le_bytes([p[10 + 2 * k], p[11 + 2 * k]]));
            }
        }
    }
    out
}

/// The figure a cut can leave a corpse of: a wild or NPC figure that is not the avatar, made dead
/// and given a unit whose table row holds meat (the first unit with more than 10).
fn make_corpse(world: &mut World, env: &Env) -> u16 {
    let unit = env
        .rts
        .meat
        .iter()
        .find(|(_, meat)| **meat > 10)
        .map(|(unit, _)| *unit)
        .expect("a unit row with MeatAmount");
    let figure = world
        .figures()
        .find(|(_, f)| {
            !f.is_free() && !f.has_flag(figure_flags::DEAD) && f.owner == 0 && f.unit_id != 0
        })
        .map(|(index, _)| index)
        .expect("an unowned figure");
    let f = world.figure_mut(figure).unwrap();
    f.unit_id = unit;
    f.stats.life.base = 0;
    f.flags |= figure_flags::DEAD;
    figure
}

#[test]
fn the_meat_a_retail_save_holds_is_the_worlds_after_a_load() {
    let Some(env) = env() else {
        println!("skip: install or corpus absent");
        return;
    };
    let mut seen = 0usize;
    for name in SAVES {
        let Some(bytes) = save(name) else {
            println!("skip: {name} absent");
            return;
        };
        let (world, session) = env.load(&bytes);
        let want = packet_meat(&dump_of(&bytes));
        println!("  {name}: {} corpse meat entries", want.len());
        seen += want.len();
        assert_eq!(
            world.rts.meat, want,
            "{name}: the world's corpses hold the meat the chunk's x-data holds"
        );
        // An unchanged world writes its source save, byte for byte: the new read writes nothing.
        let written = session.save(&world).unwrap();
        assert!(
            written == bytes,
            "{name}: an unchanged save keeps its bytes"
        );
    }
    println!("T-001 saves: {seen} corpse meat entries read from chunk 0x18");
}

#[test]
fn a_cut_corpses_meat_survives_a_save_and_the_world_goes_on_equally() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell levelup.sav")) else {
        println!("skip: install, corpus or the T-001 saves absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    let corpse = make_corpse(&mut world, &env);
    let full = world.corpse_meat(corpse);
    assert!(full > 10, "the corpse's unit holds {full} meat");
    let left = full - 10;
    // A hunter's cut: 10 meat taken off the corpse (0x006EB800).
    world.rts.meat.insert(corpse, left);
    let written = session.save(&world).unwrap();

    // The engine's own chunk carries it: a corpse figure's x-data key 0x32.
    assert_eq!(
        packet_meat(&dump_of(&written)).get(&corpse),
        Some(&left),
        "the written dump holds the meat left under the corpse's key 0x32"
    );

    // Load it back: the corpse is the cut one, not a fresh one.
    let (mut loaded, loaded_session) = env.load(&written);
    assert_eq!(
        loaded.rts.meat.get(&corpse),
        Some(&left),
        "the meat left comes back"
    );
    assert_eq!(
        loaded.corpse_meat(corpse),
        left,
        "the rules read the meat left, not the unit's amount"
    );
    assert_eq!(
        loaded.sync_report(),
        world.sync_report(),
        "the loaded world is the one that saved"
    );

    // A second save of the reloaded world is the same file (the meat packet is written back as
    // it was read).
    let again = loaded_session.save(&loaded).unwrap();
    assert!(again == written, "a second save is the same file");

    // Both go on: 60 ticks with the same world, tick by tick.
    for tick in 0..60u64 {
        world.step(&mut GridPlanner);
        loaded.step(&mut GridPlanner);
        assert_eq!(
            world.sync_report(),
            loaded.sync_report(),
            "tick {tick}: the world that saved and the loaded one stay equal"
        );
    }
    assert_eq!(world.tick, loaded.tick);
}

#[test]
fn a_used_up_corpse_stays_used_up_through_a_save() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 saves absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    let corpse = make_corpse(&mut world, &env);
    let full = world.corpse_meat(corpse);
    assert!(full > 10, "the corpse's unit holds {full} meat");
    // The last cut of a corpse that had 10: nothing is left, and the engine keeps the 0 so no
    // collector takes it again (RTS-01-19).
    world.rts.meat.insert(corpse, 0);
    let written = session.save(&world).unwrap();
    assert_eq!(
        packet_meat(&dump_of(&written)).get(&corpse),
        Some(&0),
        "a used-up corpse writes the key with 0"
    );
    let (loaded, _) = env.load(&written);
    assert_eq!(loaded.corpse_meat(corpse), 0, "the corpse is still used up");
    assert_eq!(loaded.rts.meat.get(&corpse), Some(&0));
    assert_eq!(loaded.sync_report(), world.sync_report());
}
