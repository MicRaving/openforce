// SPDX-License-Identifier: GPL-3.0-or-later
//! A mod race (race 8: its own building and workers) survives a save and a load (RACE-NEW,
//! the faction limit): the building record and the figures keep the race byte, and a second
//! save of the loaded world is the same file.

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
use sf_game::rts::{good, RtsCatalog};
use sf_game::{Cell, JobTable, World};
use sf_gamesave::{load, LoadContext, SaveSession};

const MAIN: &str = r"D:\spellforce_reconstruction\Rust";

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
    Some(Env {
        corpus,
        jobs,
        footprints: Arc::new(FootprintCatalog::from_database(&db)),
        rts: Arc::new(RtsCatalog::from_database(&db)),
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
        (world, session)
    }
}

#[test]
fn a_mod_races_building_and_workers_save_and_load_back() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    // A catalogue that knows race 8: one headquarters building, the race row and a creature.
    let mut catalog = (*env.rts).clone();
    let hq = 201u8;
    catalog.buildings.insert(
        hq,
        sf_game::rts::catalog::BuildingDef {
            id: hq,
            race: 8,
            worker_places: 2,
            max_workers: 6,
            life: 900,
            cost: vec![(good::WOOD, 30)],
            ..Default::default()
        },
    );
    catalog.race_defs.insert(
        8,
        sf_game::rts::catalog::RaceDef {
            race: 8,
            headquarters: (hq, hq, hq),
            monument: 0x1000,
            rune_race: 8,
            engine_race: 0,
        },
    );
    catalog.creatures.insert(601, (1, 8));
    world.rts.catalog = Some(Arc::new(catalog));
    assert!(world.is_player_race(8), "the race table names race 8");

    // Two workers of race 8 and the race's headquarters, finished beside them.
    let hero = world
        .figure(1)
        .map(|f| f.cell)
        .unwrap_or(Cell::new(190, 290));
    let mut workers = Vec::new();
    for dx in 0..2u16 {
        let slot = world.free_slot().unwrap();
        let f = sf_game::Figure {
            owner: 1,
            race: 8,
            cell: Cell::new(hero.x + 3 + dx, hero.y + 3),
            ..sf_game::Figure::default()
        };
        world.insert(slot, f);
        workers.push(slot);
    }
    world.rts.stocks.get_mut(1).add(1, good::WOOD, 500);
    let site = (-80i32..=80)
        .flat_map(|dx| (-80i32..=80).map(move |dy| (dx, dy)))
        .filter(|&(dx, dy)| dx.abs() + dy.abs() > 6)
        .filter_map(|(dx, dy)| {
            let c = Cell::new(
                u16::try_from(i32::from(hero.x) + dx).ok()?,
                u16::try_from(i32::from(hero.y) + dy).ok()?,
            );
            world.site_free(hq, c, 0).then_some(c)
        })
        .next()
        .expect("a free site near the hero");
    let building = world
        .place_building(1, hq, site, 0, &[])
        .expect("place the race's headquarters");
    world.complete_building(building);

    let written = session.save(&world).unwrap();
    let (back, session2) = env.load(&written);
    let rec = back
        .rts
        .records
        .get(&building)
        .expect("the building is back");
    assert_eq!((rec.kind, rec.race, rec.owner), (hq, 8, 1));
    assert!(rec.is_complete(), "still complete");
    for w in &workers {
        let f = back.figure(*w).expect("the worker is back");
        assert_eq!((f.race, f.owner), (8, 1), "worker {w}");
    }
    assert_eq!(
        back.rts.stocks.get(1).amount(0, good::WOOD),
        world.rts.stocks.get(1).amount(0, good::WOOD),
        "the wood (the cost was paid before the save)"
    );
    assert!(
        session2.save(&back).unwrap() == written,
        "the second save is the same file"
    );
}
