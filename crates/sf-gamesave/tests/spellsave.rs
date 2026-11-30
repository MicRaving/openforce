// SPDX-License-Identifier: GPL-3.0-or-later
//! The spell memory in saves (SPELL-01-25): DB chunk `0x07DB` loads from the T-001 saves, an
//! unchanged world writes the source bytes, and a memory changed in OpenForce is written in the
//! engine's rows and loads back equal. Skips without the install, the corpus or the saves.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sf_assets::DesDocument;
use sf_game::footprint::FootprintCatalog;
use sf_game::heroes::HeroCatalog;
use sf_game::rts::RtsCatalog;
use sf_game::{JobTable, World};
use sf_gamesave::{herosave, load, LoadContext, SaveSession};

const MAIN: &str = r"D:\spellforce_reconstruction\Rust";
const SAVES: [&str; 4] = [
    "Grarg~000_Greyfell start.sav",
    "Grarg~000_Greyfell.sav",
    "Grarg~000_Greyfell levelup.sav",
    "Grarg~AUTOSAVE.sav",
];

fn env_or(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

fn t001(name: &str) -> Option<Vec<u8>> {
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
    heroes: Arc<HeroCatalog>,
    units: Arc<sf_game::UnitCatalog>,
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
    Some(Env {
        corpus,
        jobs,
        footprints: Arc::new(FootprintCatalog::from_database(&db)),
        rts: Arc::new(RtsCatalog::from_database(&db)),
        heroes: Arc::new(HeroCatalog::from_database(&db)),
        units: Arc::new(sf_game::UnitCatalog::from_database(&db)),
    })
}

impl Env {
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
        let doc = sf_map::MapDocument::load(&self.corpus.join(rel)).unwrap();
        world.init_rts(&doc, Some(self.rts.clone()), Some(self.footprints.clone()));
        session.apply_rts(&mut world).unwrap();
        world.heroes.catalog = Some(self.heroes.clone());
        world.units = Some(self.units.clone());
        (world, session)
    }
}

#[test]
fn the_spell_memory_of_the_t001_saves_loads_and_resaves_byte_equal() {
    let Some(env) = env() else {
        println!("skip: install or corpus absent");
        return;
    };
    let mut seen = 0;
    for name in SAVES {
        let Some(bytes) = t001(name) else {
            println!("skip: {name} absent");
            continue;
        };
        let (world, session) = env.load(&bytes);
        let memory = world.spell_memory(1, 0);
        println!("{name}: avatar memory {memory:?}");
        assert!(
            world.has_spell_memory(1, 0),
            "{name}: the avatar's chunk is read"
        );
        // T-001's avatar is the Pain hero: item 1578 in slot 0 (SAVE-01-15).
        assert_eq!(memory[0], 1578, "{name}");
        assert!(memory[1..].iter().all(|m| *m == 0), "{name}");
        assert_eq!(
            session.save(&world).unwrap(),
            bytes,
            "{name}: unchanged, the source"
        );
        seen += 1;
    }
    if seen == 0 {
        println!("skip: no T-001 save");
    }
}

#[test]
fn a_changed_memory_is_written_in_the_engines_rows_and_loads_back() {
    let (Some(env), Some(bytes)) = (env(), t001("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    // Pain's item to slot 4, a second spell (Healing Level 1, 43) to slot 7.
    let mut memory = [0u16; 10];
    memory[4] = 1578;
    memory[7] = 43;
    world.set_spell_memory(1, 0, None, memory);
    let saved = session.save(&world).unwrap();
    assert_ne!(saved, bytes);
    let save = sf_save::SaveFile::parse(&saved).unwrap();
    let name = save
        .dump_names()
        .into_iter()
        .find(|n| n.eq_ignore_ascii_case("DB.sav"))
        .unwrap();
    let db = save.dump(&name).unwrap();
    let c = db.chunk(herosave::MEMORY_CHUNK, 0).unwrap();
    assert_eq!(c.version, 2);
    let rows = sf_gamesave::lootsave::decode_rows(&c.payload).unwrap();
    let got: Vec<(u32, u16, u16, u16)> = rows
        .iter()
        .map(|r| (r.player, r.slot, r.item, r.count))
        .collect();
    assert_eq!(got, vec![(100, 4, 1578, 1), (100, 7, 43, 1)]);
    // The other characters' chunks are untouched.
    for slot in 1..6 {
        let was = sf_save::SaveFile::parse(&bytes).unwrap();
        let was_db = was.dump(&name).unwrap();
        assert_eq!(
            db.chunk(herosave::MEMORY_CHUNK, slot).map(|c| &c.payload),
            was_db
                .chunk(herosave::MEMORY_CHUNK, slot)
                .map(|c| &c.payload)
        );
    }
    // It loads back equal and resaves to the same bytes.
    let (again, session2) = env.load(&saved);
    assert_eq!(again.spell_memory(1, 0), memory);
    assert_eq!(session2.save(&again).unwrap(), saved);
}
