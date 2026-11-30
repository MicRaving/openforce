// SPDX-License-Identifier: GPL-3.0-or-later
//! O5-4 / SAVE-01-T53: a retail save carries every map the player left as its own engine file
//! (`<map stem>.sav` beside the current map's dump), and the loader hands them to a revisit.
//! Reads copies under `target\revisit9-final\saves\` (never in the repo) and skips without them.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::sync::Arc;

use sf_assets::DesDocument;
use sf_game::footprint::FootprintCatalog;
use sf_game::JobTable;
use sf_gamesave::{load, platform, LoadContext};

fn env_or(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

#[test]
fn a_retail_saves_visited_maps_are_dumps_a_revisit_restores() {
    let install = env_or(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let corpus = env_or(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    let saves = PathBuf::from(r"D:\spellforce_reconstruction\Rust\target\revisit9-final\saves");
    let cff = install.join("data").join("GameData.cff");
    if !install.join("pak").is_dir() || !cff.is_file() || !corpus.is_dir() || !saves.is_dir() {
        println!("skip: no install or no copied saves");
        return;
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
    let c = corpus.clone();
    let read_map = move |p: &str| std::fs::read(c.join(p.replace('\\', "/"))).ok();
    let ctx = LoadContext {
        jobs: jobs.clone(),
        footprints: Some(&footprints),
        map_bytes: &read_map,
    };
    let start_path = saves.join("Grarg~000_Greyfell start.sav");
    if !start_path.is_file() {
        println!("skip: no start save copy");
        return;
    }
    let (start_world, start_session) = load(&std::fs::read(&start_path).unwrap(), &ctx).unwrap();
    let start_machines = start_session.script_chunks().unwrap().machines;
    let hostile = |w: &sf_game::World| {
        w.figures()
            .filter(|(_, f)| f.owner != 1 && !f.is_free())
            .count()
    };
    let start_hostile = hostile(&start_world);
    // The avatar's own relation (`World::enemies`, 0x006FE7B9): the metric must say "hostile" on
    // the map's start, or a zero after a revisit would prove nothing.
    let hero = start_world
        .figures()
        .find(|(_, f)| f.owner == 1 && !f.is_free())
        .map(|(_, f)| f.clone())
        .expect("the start save's avatar");
    let enemies = |w: &sf_game::World| {
        w.figures()
            .filter(|(_, f)| !f.is_free() && f.owner != 1 && w.enemies(&hero, f))
            .count()
    };
    let start_enemies = enemies(&start_world);
    println!("start: {start_hostile} non-player figures, {start_enemies} hostile to the avatar");
    assert!(
        start_enemies > 0,
        "the relation test finds hostile figures at the start"
    );
    let start_tick = start_world.tick;

    let mut checked = 0;
    for name in [
        "udo~001_liannon.sav",
        "udo~001_liannon 2.sav",
        "MicRaving~001_liannon.sav",
        "MicRaving~002_eloni.sav",
    ] {
        let path = saves.join(name);
        if !path.is_file() {
            continue;
        }
        let (_world, session) = load(&std::fs::read(&path).unwrap(), &ctx).unwrap();
        let stems: Vec<&str> = session.dumps().iter().map(|d| d.stem.as_str()).collect();
        println!(
            "{name}: visited maps {stems:?}, issues {:?}",
            session.load_issues()
        );
        let dump = session
            .dumps()
            .iter()
            .find(|d| d.stem.eq_ignore_ascii_case("000_Greyfell"))
            .unwrap_or_else(|| panic!("{name}: the save's Greyfell is not a dump"));
        assert_eq!(dump.platform, 63, "{name}: Greyfell's platform");
        let machines = &dump.scripts.as_ref().expect("scripts").machines;
        assert!(!machines.entries.is_empty(), "{name}: Greyfell's machines");
        assert_ne!(
            machines, &start_machines,
            "{name}: the machines are those of the play, not the start's"
        );

        // The revisit: the freshly built map takes the dump (the shell's `overlay_dump`).
        let (mut world, _s) = load(&std::fs::read(&start_path).unwrap(), &ctx).unwrap();
        let problems = platform::apply(&mut world, dump).unwrap();
        println!(
            "{name}: Greyfell hostile {} -> {} (start {start_hostile}), tick {} -> {}, chests {}, corpses {}, problems {problems:?}",
            hostile(&start_world),
            hostile(&world),
            start_tick,
            world.tick,
            dump.chests.len(),
            dump.corpses.len()
        );
        let mut owners = std::collections::BTreeMap::<u8, usize>::new();
        for (_, f) in world.figures().filter(|(_, f)| !f.is_free()) {
            *owners.entry(f.owner as u8).or_default() += 1;
        }
        println!("{name}: figures by owner {owners:?}");
        let hist = |w: &sf_game::World| {
            let mut m = std::collections::BTreeMap::<u16, usize>::new();
            for (_, f) in w.figures().filter(|(_, f)| !f.is_free()) {
                *m.entry(f.unit_id).or_default() += 1;
            }
            m
        };
        println!("{name}: units in dump {:?}", hist(&world));
        println!("{name}: units at start {:?}", hist(&start_world));
        println!(
            "{name}: hostile to the avatar {} (start {start_enemies})",
            enemies(&world)
        );
        assert!(
            enemies(&world) < start_enemies,
            "{name}: the enemies the player killed stay dead"
        );
        assert!(world.tick > start_tick, "{name}: the clock is the play's");
        assert!(
            hostile(&world) < start_hostile,
            "{name}: dead enemies stay dead ({} of {start_hostile} left)",
            hostile(&world)
        );
        checked += 1;

        // The save written back unchanged is the source file (the engine's files stay in it).
        let again = session.save(&_world).unwrap();
        assert_eq!(
            again,
            std::fs::read(&path).unwrap(),
            "{name}: an unchanged resave is the same file"
        );
    }
    assert!(
        checked > 0,
        "no retail save with a visited Greyfell was found"
    );
}
