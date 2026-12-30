// SPDX-License-Identifier: GPL-3.0-or-later
//! The per-map platform dump (CAMPAIGN-01-08/-09): a map captured on leaving and overlaid on the
//! fresh `.map` on a revisit keeps its figures, buildings, RTS state, fog, loot and clock, and the
//! save trailer carries the dumps of every visited map (SAVE-01-T8).
//!
//! Corpus tests: they skip when the install or the unpacked tree is absent. Writes only into a
//! temporary directory.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sf_assets::DesDocument;
use sf_game::fog::FogOfWar;
use sf_game::footprint::FootprintCatalog;
use sf_game::savegame::same_state;
use sf_game::units::UnitCatalog;
use sf_game::{Cell, GridPlanner, JobTable, MapGrid, World};
use sf_gamesave::figrecord::EngineDefaults;
use sf_gamesave::fresh::{
    build_save_with_dumps, retail_map_path, FreshInputs, FreshSpec, Overrides,
};
use sf_gamesave::platform::{self, Capture, PlatformDump};
use sf_gamesave::LoadContext;
use sf_map::MapDocument;

fn env_or(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

struct Env {
    corpus: PathBuf,
    jobs: JobTable,
    database: sf_data::Database,
    footprints: FootprintCatalog,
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
    let database = sf_data::Database::load(&cff).unwrap();
    let footprints = FootprintCatalog::from_database(&database);
    Some(Env {
        corpus,
        jobs,
        database,
        footprints,
    })
}

impl Env {
    /// The world a map starts as: the `.map`'s grid and placements, the RTS state from the map,
    /// the chests rolled, the platform number.
    fn world(&self, map: &Path, platform: u32) -> (World, MapDocument) {
        let doc = MapDocument::load(map).unwrap();
        let grid = MapGrid::from_map_with(&doc, Some(&self.footprints)).unwrap();
        let mut world = World::new(grid, self.jobs.clone());
        world.platform = platform;
        world.place_campaign_objects(&doc);
        // The map's weather roulette (chunk `0x2C`), as the app's own world build sets it: a dump
        // restore must keep it (the scheduler's step words come from the dump, the wheel from the
        // map).
        world.set_weather_roulette(
            doc.views
                .byte_list
                .as_ref()
                .map(|b| b.values.clone())
                .unwrap_or_default(),
        );
        world.loot.catalog = Some(sf_game::LootCatalog::from_database(&self.database));
        world.buildings = sf_game::buildings::Buildings::from_map(&doc);
        let rts = sf_game::rts::catalog::RtsCatalog::from_database(&self.database);
        world.init_rts(
            &doc,
            Some(Arc::new(rts)),
            Some(Arc::new(self.footprints.clone())),
        );
        let units = UnitCatalog::from_database(&self.database);
        world.units = Some(Arc::new(units.clone()));
        world.populate_from_map(&doc, &units);
        (world, doc)
    }

    fn capture(&self, world: &World, doc: &MapDocument, map: &Path, platform: u32) -> PlatformDump {
        let map_path = retail_map_path(map);
        platform::capture(Capture {
            world,
            doc,
            database: Some(&self.database),
            player: "Grarg",
            map_path: &map_path,
            platform,
            avatar: None,
            scripts: None,
            fog: Some(fog_of(world)),
        })
        .unwrap()
    }
}

/// A non-empty fog: a reveal around a corner of the map.
fn fog_of(world: &World) -> FogOfWar {
    let side = world.grid.size();
    let mut fog = FogOfWar::new(side);
    fog.reveal(&world.grid, Cell::new(side / 2, side / 2), 25);
    fog
}

/// The creation defaults a dump writes (SAVE-01-T6): apply them to a never-left world so the
/// in-memory figure records match what a reload sees.
fn apply_defaults(env: &Env, world: &mut World, avatar: Option<u16>) {
    let defaults = EngineDefaults::from_database(Some(&env.database));
    let handles: Vec<u16> = world.figures().map(|(h, _)| h).collect();
    for h in handles {
        if let Some(figure) = world.figure_mut(h) {
            defaults.apply_modelled(figure, Some(h) == avatar);
        }
    }
}

fn greyfell(env: &Env) -> Option<(World, MapDocument, PathBuf)> {
    let map = env.corpus.join("map/campaign/000_Greyfell.map");
    if !map.is_file() {
        return None;
    }
    let (world, doc) = env.world(&map, 63);
    Some((world, doc, map))
}

#[test]
fn a_dump_restores_a_map_that_runs_identically() {
    let Some(env) = env() else {
        eprintln!("skipped: no install or corpus");
        return;
    };
    let Some((mut never_left, doc, map)) = greyfell(&env) else {
        eprintln!("skipped: no 000_Greyfell.map");
        return;
    };
    // Let the map run a little and change what a revisit must keep: a figure, the stock, a
    // monument's owner and timer, chest and corpse loot.
    for _ in 0..40 {
        never_left.step(&mut GridPlanner);
    }
    let worker = never_left
        .spawn_figure(0, Cell::new(280, 250), 1)
        .expect("a free figure slot");
    never_left.rts.stocks.get_mut(1).amounts[0][0] = 777;
    let stone = never_left
        .rts
        .monuments
        .values()
        .find(|m| m.is_bindstone())
        .map(|m| m.object)
        .expect("Greyfell's bindstone");
    if let Some(m) = never_left.rts.monuments.get_mut(&stone) {
        m.owner = 1;
        m.timer = 7;
    }
    never_left.loot.set_chest_items(5, vec![684, 685]);
    never_left.loot.set_corpse_items(worker, vec![578]);

    let dump = env.capture(&never_left, &doc, &map, 63);
    assert_eq!(dump.stem, "000_Greyfell");
    assert_eq!(dump.platform, 63);
    // The image a save carries survives its own encode.
    let image = dump.encode().unwrap();
    assert_eq!(PlatformDump::decode(&image).unwrap(), dump);

    // A fresh build of the same map, overlaid with the dump (SAVE-01-09).
    let (mut back, _) = env.world(&map, 63);
    platform::apply(&mut back, &dump).unwrap();
    assert_eq!(back.tick, never_left.tick);
    assert_eq!(back.rng, never_left.rng);
    assert_eq!(
        back.figure(worker).map(|f| f.cell),
        Some(Cell::new(280, 250)),
        "the figure placed before leaving is back"
    );
    assert_eq!(back.rts.stocks.get(1).amounts[0][0], 777);
    assert_eq!(
        back.rts.monuments.get(&stone).map(|m| (m.owner, m.timer)),
        Some((1, 7))
    );
    assert_eq!(
        back.loot.chest_items(5).map(<[u16]>::to_vec),
        Some(vec![684, 685])
    );
    assert_eq!(
        back.loot.corpse_items(worker).to_vec(),
        vec![578],
        "the corpse's loot came with the dump"
    );
    assert_eq!(dump.fog, Some(fog_of(&never_left)));

    // The never-left world gets the creation defaults a dump writes (SAVE-01-T6), so the whole
    // record compares; what the sim reads is the same either way.
    apply_defaults(&env, &mut never_left, None);
    assert!(same_state(&never_left, &back), "the restored world differs");

    // Hash equality over the next ticks: the same figures, random stream, grid, deposits, AI and
    // loot stream run the two worlds the same way.
    for tick in 0..60 {
        never_left.step(&mut GridPlanner);
        back.step(&mut GridPlanner);
        assert_eq!(
            never_left.state_hash(),
            back.state_hash(),
            "the worlds diverge at tick {}",
            never_left.tick - 60 + tick
        );
        assert_eq!(never_left.rng, back.rng);
    }
    assert!(same_state(&never_left, &back));
}

#[test]
fn the_dump_leaves_the_avatar_to_the_player_database() {
    let Some(env) = env() else {
        eprintln!("skipped: no install or corpus");
        return;
    };
    let Some((mut world, doc, map)) = greyfell(&env) else {
        eprintln!("skipped: no 000_Greyfell.map");
        return;
    };
    let hero = world
        .spawn_figure(0, Cell::new(200, 200), 1)
        .expect("a free slot");
    let map_path = retail_map_path(&map);
    let dump = platform::capture(Capture {
        world: &world,
        doc: &doc,
        database: Some(&env.database),
        player: "Grarg",
        map_path: &map_path,
        platform: 63,
        avatar: Some(hero),
        scripts: None,
        fog: None,
    })
    .unwrap();
    let stream = sf_game::savegame::FigureStream::parse(
        &dump.chunk(0x10, 0).expect("the figure chunk").payload,
    )
    .unwrap();
    assert!(
        !stream.records.contains_key(&hero),
        "the avatar is not in the map's dump"
    );
    let (mut back, _) = env.world(&map, 63);
    platform::apply(&mut back, &dump).unwrap();
    assert!(
        back.figure(hero).is_none(),
        "the dump does not recreate the avatar"
    );
}

#[test]
fn a_save_carries_the_dumps_of_every_visited_map() {
    let Some(env) = env() else {
        eprintln!("skipped: no install or corpus");
        return;
    };
    let Some((mut greyfell_world, greyfell_doc, greyfell_map)) = greyfell(&env) else {
        eprintln!("skipped: no 000_Greyfell.map");
        return;
    };
    let liannon_map = env.corpus.join("map/campaign/001_liannon.map");
    if !liannon_map.is_file() {
        eprintln!("skipped: no 001_liannon.map");
        return;
    }
    let (liannon_world, liannon_doc) = env.world(&liannon_map, 1);
    let greyfell_dump = env.capture(&greyfell_world, &greyfell_doc, &greyfell_map, 63);
    let liannon_dump = env.capture(&liannon_world, &liannon_doc, &liannon_map, 1);
    assert_eq!(liannon_dump.stem, "001_liannon");

    // The save a game on Greyfell writes: its own dump is the 0x24 slot, the other visited maps
    // ride in the 0x1B5A trailer.
    let spec = FreshSpec {
        player: "Grarg".into(),
        map_path: retail_map_path(&greyfell_map),
        label: "QUICKSAVE".into(),
        timestamp: 1_000_000_000,
        avatar: None,
    };
    apply_defaults(&env, &mut greyfell_world, None);
    let inputs = FreshInputs {
        world: &greyfell_world,
        doc: &greyfell_doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let dumps = vec![greyfell_dump.clone(), liannon_dump.clone()];
    let bytes = build_save_with_dumps(&inputs, &Overrides::default(), &dumps).unwrap();

    let parsed = sf_save::SaveFile::parse(&bytes).unwrap();
    let list = parsed.chunk(0x1B5A, 0).expect("the list chunk");
    assert_eq!(platform::read_trailer(&list.payload).unwrap(), dumps);
    assert_eq!(
        platform::engine_list_len(&list.payload),
        Some(4),
        "the engine's own list is empty (n = 0)"
    );

    // Loading the save returns the dumps, and an unchanged resave is the same file.
    let corpus = env.corpus.clone();
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = LoadContext {
        jobs: env.jobs.clone(),
        footprints: Some(&env.footprints),
        map_bytes: &read_map,
    };
    let (loaded, session) = sf_gamesave::load(&bytes, &ctx).unwrap();
    assert_eq!(session.dumps(), dumps.as_slice());
    assert_eq!(session.save(&loaded).unwrap(), bytes);

    // And a save that never left its first map carries no trailer at all.
    let plain = build_save_with_dumps(&inputs, &Overrides::default(), &[]).unwrap();
    let list = sf_save::SaveFile::parse(&plain)
        .unwrap()
        .chunk(0x1B5A, 0)
        .unwrap()
        .payload
        .clone();
    assert_eq!(list, vec![0, 0, 0, 0]);
}

/// Item 12: a save is the state, so a reload's ground follows it. A building the save lost keeps
/// no blocked cell behind, and a gate a script changed (kind 803 for its closed 800) blocks as
/// the saved row says - the map's own placement, still in the fresh build under the dump, must not
/// win.
#[test]
fn a_dump_follows_its_buildings_and_objects_in_the_ground() {
    use sf_game::map::cell_flags as cf;
    let Some(env) = env() else {
        eprintln!("skipped: no install or corpus");
        return;
    };
    let Some((mut world, doc, map)) = greyfell(&env) else {
        eprintln!("skipped: no 000_Greyfell.map");
        return;
    };
    // A complete building of the map, and one solid cell of its footprint.
    let (index, cell, angle) = world
        .rts
        .records
        .iter()
        .find(|(_, r)| r.is_complete() && r.owner != sf_game::buildings::NO_OWNER)
        .map(|(i, r)| (*i, r.cell, r.angle))
        .expect("Greyfell places a building");
    let kind = world.rts.records.get(&index).map(|r| r.kind).unwrap_or(0);
    let solid = world
        .building_cells(kind, angle)
        .into_iter()
        .filter_map(|(dx, dy, _)| {
            let x = u16::try_from(i32::from(cell.x) + dx).ok()?;
            let y = u16::try_from(i32::from(cell.y) + dy).ok()?;
            Some(Cell::new(x, y))
        })
        .find(|c| world.grid.flags(*c) & cf::BLOCKED != 0)
        .expect("the building blocks a cell");
    // The teardown of a fallen building: the record and the script table's row go.
    world.rts.records.remove(&index);
    world.buildings.remove(index);

    // A gate the map places, changed to another kind that does not block through the world's own
    // object path; the first kind that opens its cell wins.
    let candidates: Vec<u16> = world.map_objects.iter().map(|o| o.kind).collect();
    let blocking: Vec<(Cell, u16)> = world
        .map_objects
        .iter()
        .filter(|o| world.grid.flags(o.cell) & cf::BLOCKED != 0)
        .map(|o| (o.cell, o.kind))
        .collect();
    let mut gate = None;
    for (cell, was) in blocking {
        for kind in &candidates {
            if *kind == was || !world.change_map_object(cell, *kind, None) {
                continue;
            }
            if world.grid.flags(cell) & cf::BLOCKED == 0 {
                gate = Some((cell, *kind));
                break;
            }
            world.change_map_object(cell, was, None);
        }
        if gate.is_some() {
            break;
        }
    }
    let Some((gate_cell, gate_kind)) = gate else {
        eprintln!("skipped: Greyfell's objects offer no blocking to non-blocking change");
        return;
    };

    let dump = env.capture(&world, &doc, &map, 63);
    let (mut back, _) = env.world(&map, 63);
    assert!(
        back.grid.flags(solid) & cf::BLOCKED != 0,
        "the fresh map places the building"
    );
    assert!(
        back.grid.flags(gate_cell) & cf::BLOCKED != 0,
        "the fresh map's gate blocks"
    );
    platform::apply(&mut back, &dump).unwrap();
    assert!(
        !back.rts.records.contains_key(&index),
        "the destroyed building is gone"
    );
    assert!(
        back.rts.records.values().all(|r| r.cell != cell),
        "no record took its cell"
    );
    assert!(
        back.grid.flags(solid) & cf::BLOCKED == 0,
        "the destroyed building leaves no blocked cell"
    );
    assert_eq!(
        back.map_objects.at(gate_cell).map(|o| o.kind),
        Some(gate_kind),
        "the save's object row is the gate's state"
    );
    assert!(
        back.grid.flags(gate_cell) & cf::BLOCKED == 0,
        "the open gate blocks nothing after the load"
    );
}

/// The owner's 11-18 row (SAVE-01-T10): Liannon's Torfeste gate opened (n3132, 2013 -> 2024) and
/// the orc camp hut burnt (building 1, kind 115, torn down) survive the per-map store both ways:
/// the dump a portal travel keeps and overlays on the fresh `.map`, and a save written on the map
/// after it was reached by a portal (the fresh writer) and loaded. Base 7e09d7f3: the dump round
/// trip held, the save brought the hut back (the writer laid only the players' buildings over the
/// map's list).
#[test]
fn liannons_open_gate_and_burnt_hut_survive_a_revisit_and_its_save() {
    let Some(env) = env() else {
        eprintln!("skipped: no install or corpus");
        return;
    };
    let map = env.corpus.join("map/campaign/001_liannon.map");
    if !map.is_file() {
        eprintln!("skipped: no 001_liannon.map");
        return;
    }
    let gate = Cell::new(66, 203);
    let hut = 1u16;
    let (mut left, doc) = env.world(&map, 1);
    assert_eq!(left.map_objects.at(gate).map(|o| o.kind), Some(2013));
    assert_eq!(left.rts.records.get(&hut).map(|r| r.kind), Some(115));
    let huts = |w: &World| {
        w.rts
            .records
            .values()
            .filter(|r| r.kind == 115 && r.owner != sf_game::buildings::NO_OWNER)
            .count()
    };
    let standing = huts(&left);
    // The gate's script opens it (`ChangeObject` to the open type), the hut falls and is torn down.
    assert!(left.change_map_object(gate, 2024, None));
    left.rts.records.remove(&hut);
    left.buildings.remove(hut);
    assert_eq!(huts(&left), standing - 1);

    // Leaving: the map's dump; coming back: the fresh `.map` with the dump overlaid.
    let dump = env.capture(&left, &doc, &map, 1);
    let (mut back, _) = env.world(&map, 1);
    platform::apply(&mut back, &dump).unwrap();
    assert_eq!(back.map_objects.at(gate).map(|o| o.kind), Some(2024));
    assert!(!back.rts.records.contains_key(&hut));
    assert!(back.buildings.get(hut).is_none());
    assert_eq!(huts(&back), standing - 1);

    // A save on the revisited map (no source save: the fresh writer) and its load.
    let spec = FreshSpec {
        player: "Grarg".into(),
        map_path: retail_map_path(&map),
        label: "QUICKSAVE".into(),
        timestamp: 1_000_000_000,
        avatar: None,
    };
    let inputs = FreshInputs {
        world: &back,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let bytes = build_save_with_dumps(&inputs, &Overrides::default(), &[]).unwrap();
    let corpus = env.corpus.clone();
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = LoadContext {
        jobs: env.jobs.clone(),
        footprints: Some(&env.footprints),
        map_bytes: &read_map,
    };
    let (mut loaded, session) = sf_gamesave::load(&bytes, &ctx).unwrap();
    let rts = sf_game::rts::catalog::RtsCatalog::from_database(&env.database);
    loaded.init_rts(
        &doc,
        Some(Arc::new(rts)),
        Some(Arc::new(env.footprints.clone())),
    );
    session.apply_rts(&mut loaded).unwrap();
    assert_eq!(loaded.map_objects.at(gate).map(|o| o.kind), Some(2024));
    assert!(
        loaded.buildings.get(hut).is_none(),
        "the burnt hut is not in the save's building table"
    );
    assert!(!loaded.rts.records.contains_key(&hut));
    assert_eq!(huts(&loaded), standing - 1);
    // The buildings that still stand keep the world's records (life included), not the map's.
    for (i, r) in &back.rts.records {
        let l = loaded
            .rts
            .records
            .get(i)
            .expect("a standing building stays");
        assert_eq!((l.kind, l.cell, l.health), (r.kind, r.cell, r.health));
    }
}

/// REVISIT-006: a part of the RTS state the reader refuses does not stop the parts after it. The
/// production queues and the monument slots are damaged; the objects table (an opened gate), the
/// building table (a burnt hut) and the loot still restore, and the damage is named in the list
/// `apply` hands back. Base: the first refusal ended `rtssave::apply`, so the gate came back
/// closed.
#[test]
fn a_part_the_rts_reader_refuses_does_not_stop_the_parts_after_it() {
    let Some(env) = env() else {
        eprintln!("skipped: no install or corpus");
        return;
    };
    let map = env.corpus.join("map/campaign/001_liannon.map");
    if !map.is_file() {
        eprintln!("skipped: no 001_liannon.map");
        return;
    }
    let gate = Cell::new(66, 203);
    let hut = 1u16;
    let (mut left, doc) = env.world(&map, 1);
    assert!(left.change_map_object(gate, 2024, None));
    left.rts.records.remove(&hut);
    left.buildings.remove(hut);
    let clean = env.capture(&left, &doc, &map, 1);
    let (mut back, _) = env.world(&map, 1);
    let problems = platform::apply(&mut back, &clean).unwrap();
    assert!(
        problems.is_empty(),
        "a whole dump restores whole: {problems:?}"
    );

    let mut damaged = clean.clone();
    for id in [0x21u16, 0x33] {
        let chunk = damaged
            .chunks
            .iter_mut()
            .find(|c| c.id == id && c.slot == 0)
            .unwrap_or_else(|| panic!("the dump has chunk 0x{id:02X}"));
        chunk.payload = vec![0xFF; 3].into();
    }
    let (mut back, _) = env.world(&map, 1);
    let problems = platform::apply(&mut back, &damaged).unwrap();
    assert!(
        problems.iter().any(|p| p.contains("production queues")),
        "{problems:?}"
    );
    assert!(
        problems.iter().any(|p| p.contains("monument slots")),
        "{problems:?}"
    );
    assert_eq!(
        back.map_objects.at(gate).map(|o| o.kind),
        Some(2024),
        "the objects part still restored"
    );
    assert!(!back.rts.records.contains_key(&hut), "the buildings too");
    assert!(back.buildings.get(hut).is_none());
}

/// REVISIT-003: a map whose last building fell has no buildings. The dump and the fresh save write
/// the live table even when it is empty; before, an empty table meant "unknown" and the map's
/// original list came back standing (a map whose only buildings are an NPC camp).
#[test]
fn a_map_with_every_building_destroyed_comes_back_with_none() {
    let Some(env) = env() else {
        eprintln!("skipped: no install or corpus");
        return;
    };
    let map = env.corpus.join("map/campaign/001_liannon.map");
    if !map.is_file() {
        eprintln!("skipped: no 001_liannon.map");
        return;
    }
    let (mut left, doc) = env.world(&map, 1);
    let all: Vec<u16> = left.rts.records.keys().copied().collect();
    assert!(all.len() > 1, "Liannon places buildings");
    for index in all {
        left.rts.records.remove(&index);
        left.buildings.remove(index);
    }
    assert!(left.rts.records.is_empty() && left.buildings.iter().next().is_none());

    // The dump a portal travel keeps.
    let dump = env.capture(&left, &doc, &map, 1);
    let (mut back, _) = env.world(&map, 1);
    assert!(
        !back.rts.records.is_empty(),
        "the fresh map has its buildings"
    );
    platform::apply(&mut back, &dump).unwrap();
    assert!(
        back.rts.records.is_empty(),
        "no building stands after the revisit"
    );
    assert!(back.buildings.iter().next().is_none());

    // A save written on that map and loaded.
    let spec = FreshSpec {
        player: "Grarg".into(),
        map_path: retail_map_path(&map),
        label: "QUICKSAVE".into(),
        timestamp: 1_000_000_000,
        avatar: None,
    };
    let inputs = FreshInputs {
        world: &left,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let bytes = build_save_with_dumps(&inputs, &Overrides::default(), &[]).unwrap();
    let corpus = env.corpus.clone();
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = LoadContext {
        jobs: env.jobs.clone(),
        footprints: Some(&env.footprints),
        map_bytes: &read_map,
    };
    let (mut loaded, session) = sf_gamesave::load(&bytes, &ctx).unwrap();
    loaded.init_rts(
        &doc,
        Some(Arc::new(sf_game::rts::catalog::RtsCatalog::from_database(
            &env.database,
        ))),
        Some(Arc::new(env.footprints.clone())),
    );
    session.apply_rts(&mut loaded).unwrap();
    assert!(loaded.rts.records.is_empty(), "the save holds no building");
    assert!(loaded.buildings.iter().next().is_none());
}

/// REVISIT-004: a save from before the live building table went into the engine chunk (SAVE-01-R5)
/// holds the map's original list there, so a burnt hut stood again after the load; the trailer of
/// the same save holds the live capture of the current map. The loader takes the buildings from
/// that capture when it was made at the engine chunks' clock. The old save is built by writing the
/// engine chunks from a world whose RTS records are not live (the old writer's input) and putting
/// the live capture in the trailer, as `platform_dumps_for_save` did.
#[test]
fn a_save_from_before_the_live_table_loads_its_buildings_from_the_trailer_capture() {
    let Some(env) = env() else {
        eprintln!("skipped: no install or corpus");
        return;
    };
    let map = env.corpus.join("map/campaign/001_liannon.map");
    if !map.is_file() {
        eprintln!("skipped: no 001_liannon.map");
        return;
    }
    let hut = 1u16;
    let (mut live, doc) = env.world(&map, 1);
    live.rts.records.remove(&hut);
    live.buildings.remove(hut);
    let capture = env.capture(&live, &doc, &map, 1);

    // The engine chunks as the old writer made them: the map's own building list.
    let (mut old_input, _) = env.world(&map, 1);
    old_input.rts.records.clear();
    old_input.rts.catalog = None;
    let spec = FreshSpec {
        player: "Grarg".into(),
        map_path: retail_map_path(&map),
        label: "QUICKSAVE".into(),
        timestamp: 1_000_000_000,
        avatar: None,
    };
    let inputs = FreshInputs {
        world: &old_input,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let corpus = env.corpus.clone();
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let load = |dumps: &[PlatformDump]| {
        let bytes = build_save_with_dumps(&inputs, &Overrides::default(), dumps).unwrap();
        let ctx = LoadContext {
            jobs: env.jobs.clone(),
            footprints: Some(&env.footprints),
            map_bytes: &read_map,
        };
        let (mut loaded, session) = sf_gamesave::load(&bytes, &ctx).unwrap();
        loaded.init_rts(
            &doc,
            Some(Arc::new(sf_game::rts::catalog::RtsCatalog::from_database(
                &env.database,
            ))),
            Some(Arc::new(env.footprints.clone())),
        );
        session.apply_rts(&mut loaded).unwrap();
        loaded
    };

    // Without the trailer capture the old save's hut stands (the defect the owner saw).
    let without = load(&[]);
    assert!(
        without.rts.records.contains_key(&hut),
        "the old chunk's list"
    );
    // With it, the buildings are the live capture's.
    let with = load(std::slice::from_ref(&capture));
    assert!(
        !with.rts.records.contains_key(&hut),
        "the burnt hut stays burnt"
    );
    assert!(with.buildings.get(hut).is_none());
    assert_eq!(with.rts.records.len() + 1, without.rts.records.len());

    // A capture made at another clock is not the save's instant and is not used.
    let mut later = capture.clone();
    let clock = later.chunks.iter_mut().find(|c| c.id == 0x09).unwrap();
    let bytes = std::sync::Arc::make_mut(&mut clock.payload);
    bytes[6] = bytes[6].wrapping_add(1);
    let other = load(std::slice::from_ref(&later));
    assert!(
        other.rts.records.contains_key(&hut),
        "a capture of another moment is ignored"
    );
}

// ---------------------------------------------------------------------------------------------
// SAVE-01-R9: the spell state (SPELL-002)
// ---------------------------------------------------------------------------------------------

/// A hostile caster (unit 117, whose spell is Freeze 284) beside a hero of player 1 on Greyfell.
fn duel_world(env: &Env) -> Option<(World, MapDocument, PathBuf, u16, u16)> {
    let (mut world, doc, map) = greyfell(env)?;
    world.set_battle_rules(sf_game::BattleRules::from_database(&env.database));
    world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&env.database);
    let units = world.units.clone().expect("the unit catalog");
    let at = Cell::new(62, 173);
    let mut hero = units.build_avatar(
        &sf_game::AvatarChoice::default(),
        &sf_game::StarterKit::default(),
        at,
    );
    hero.cell = at;
    hero.destination = at;
    hero.owner = 1;
    hero.stats.life.base = 3000;
    let hero_slot = world.free_slot().expect("a free slot");
    world.insert(hero_slot, hero);
    world.start_idle(hero_slot);
    let near = world.spawn_cell(at, &[]).expect("a cell by the hero");
    let npc = world.spawn_figure(117, near, 0).expect("the caster spawns");
    world.order_attack(hero_slot, npc);
    Some((world, doc, map, hero_slot, npc))
}

/// A fresh Greyfell with the same catalogs, for a restore.
fn restore_world(env: &Env, map: &Path) -> World {
    let (mut back, _) = env.world(map, 63);
    back.set_battle_rules(sf_game::BattleRules::from_database(&env.database));
    back.handlers.spells = sf_game::spells::SpellCatalog::from_database(&env.database);
    back
}

/// Step until `hero` is held by Freeze; `None` when the resist roll saved it for the whole run.
fn until_frozen(world: &mut World, hero: u16) -> Option<u64> {
    for _ in 0..400 {
        world.step(&mut GridPlanner);
        if world
            .figure(hero)
            .is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::FREEZED))
        {
            return Some(world.tick);
        }
    }
    None
}

/// The tick the hold ends (`FREEZED` gone) within `ticks` more steps.
fn thaw_tick(world: &mut World, hero: u16, ticks: u32) -> Option<u64> {
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
        if !world
            .figure(hero)
            .is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::FREEZED))
        {
            return Some(world.tick);
        }
    }
    None
}

#[test]
fn a_frozen_figure_thaws_after_a_dump_at_the_tick_it_would_have() {
    let Some(env) = env() else {
        eprintln!("skipped: no install or corpus");
        return;
    };
    let Some((mut never_left, doc, map, hero, _npc)) = duel_world(&env) else {
        eprintln!("skipped: no 000_Greyfell.map");
        return;
    };
    let Some(frozen_at) = until_frozen(&mut never_left, hero) else {
        eprintln!("skipped: the caster's Freeze never took hold in 400 ticks");
        return;
    };
    assert!(
        never_left.handlers.spell_table.on_figure(hero).len() == 1,
        "one spell holds the hero"
    );
    let dump = env.capture(&never_left, &doc, &map, 63);

    // Through the dump's own encoding, as a map left and revisited.
    let dump = PlatformDump::decode(&dump.encode().unwrap()).unwrap();
    let mut back = restore_world(&env, &map);
    platform::apply(&mut back, &dump).unwrap();
    assert_eq!(back.tick, frozen_at);
    assert_eq!(
        back.handlers.spell_table.on_figure(hero),
        never_left.handlers.spell_table.on_figure(hero),
        "the figure's spell list came back"
    );
    assert!(back
        .figure(hero)
        .unwrap()
        .has_flag(sf_game::figure::figure_flags::FREEZED));

    let control = thaw_tick(&mut never_left, hero, 600).expect("the hold ends");
    let restored = thaw_tick(&mut back, hero, 600).expect("the restored hold ends");
    assert_eq!(
        restored, control,
        "the hold ends at the same tick with or without the leave"
    );
    assert!(control > frozen_at, "the hold lasted past the capture");

    // The state a dump without the spell image gives: the hold is on the figure and no spell
    // owns it, so nothing of its own will ever end it (the defect this fixes).
    let mut bare = PlatformDump::decode(&dump.encode().unwrap()).unwrap();
    bare.chunks
        .retain(|c| c.id != sf_gamesave::extras::DUMP_CHUNK);
    let mut stuck = restore_world(&env, &map);
    platform::apply(&mut stuck, &bare).unwrap();
    assert!(stuck
        .figure(hero)
        .unwrap()
        .has_flag(sf_game::figure::figure_flags::FREEZED));
    assert!(
        stuck.handlers.spell_table.on_figure(hero).is_empty(),
        "no spell holds the frozen figure"
    );
}
#[test]
fn the_spell_state_survives_a_save_and_its_cooldowns_run_out_on_time() {
    let Some(env) = env() else {
        eprintln!("skipped: no install or corpus");
        return;
    };
    let Some((mut never_left, doc, map, hero, npc)) = duel_world(&env) else {
        eprintln!("skipped: no 000_Greyfell.map");
        return;
    };
    let Some(_) = until_frozen(&mut never_left, hero) else {
        eprintln!("skipped: the caster's Freeze never took hold in 400 ticks");
        return;
    };
    let caster_cooldown = never_left.recharge_left(npc, 284);
    assert!(
        caster_cooldown > 0,
        "Freeze's recast is running on the caster"
    );

    // The save path: a whole save of this world, loaded again.
    let spec = FreshSpec {
        player: "Grarg".into(),
        map_path: retail_map_path(&map),
        label: "QUICKSAVE".into(),
        timestamp: 1_000_000_000,
        avatar: None,
    };
    let inputs = FreshInputs {
        world: &never_left,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let bytes = build_save_with_dumps(&inputs, &Overrides::default(), &[]).unwrap();
    let corpus = env.corpus.clone();
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = LoadContext {
        jobs: env.jobs.clone(),
        footprints: Some(&env.footprints),
        map_bytes: &read_map,
    };
    let (mut loaded, _session) = sf_gamesave::load(&bytes, &ctx).unwrap();
    loaded.set_battle_rules(sf_game::BattleRules::from_database(&env.database));
    loaded.handlers.spells = sf_game::spells::SpellCatalog::from_database(&env.database);

    assert_eq!(
        loaded.recharge_left(npc, 284),
        caster_cooldown,
        "the cooldown came back"
    );
    assert_eq!(
        loaded.handlers.spell_table.len(),
        never_left.handlers.spell_table.len()
    );
    assert_eq!(loaded.visual_effects.len(), never_left.visual_effects.len());
    let control = thaw_tick(&mut never_left, hero, 600).expect("the hold ends");
    let restored = thaw_tick(&mut loaded, hero, 600).expect("the restored hold ends");
    assert_eq!(restored, control);
    // The cooldown ends on the same tick too.
    assert_eq!(
        loaded.recharge_left(npc, 284),
        never_left.recharge_left(npc, 284)
    );
}

/// RTS-01-14/-23: a map dump carries the object manager's field list (chunk `0x29` v1: `u16` ids
/// in sowing order, 0x0071DB20) and the cell array's work marks (`0x100`), and the way back
/// restores both. The retail proof is the Campaign3 autosave's Onyx Shores dump: 55 sown fields and
/// 89 marked cells; a capture of the restored map writes the same list, byte for byte.
#[test]
fn a_map_dump_carries_the_sown_fields_and_their_work_marks() {
    let Some(env) = env() else {
        eprintln!("skipped: no install or corpus");
        return;
    };
    let install = env_or(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let save = install
        .join("save")
        .join("campaign3")
        .join("MicRaving~AUTOSAVE.sav");
    let Ok(bytes) = std::fs::read(&save) else {
        eprintln!("skipped: {save:?} absent");
        return;
    };
    let corpus = env.corpus.clone();
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = LoadContext {
        jobs: env.jobs.clone(),
        footprints: Some(&env.footprints),
        map_bytes: &read_map,
    };
    let (_current, session) = sf_gamesave::load(&bytes, &ctx).unwrap();
    let Some(p203) = session
        .dumps()
        .iter()
        .find(|d| d.stem.eq_ignore_ascii_case("P203_Onyx_Shores"))
        .cloned()
    else {
        eprintln!("skipped: the autosave carries no Onyx Shores dump");
        return;
    };
    let chunk = p203.chunk(0x29, 0).expect("the retail field list");
    assert_eq!(chunk.version, 1);
    let ids: Vec<u16> = chunk
        .payload
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
        .collect();
    assert_eq!(ids.len(), 55, "Onyx Shores' sown fields");
    let map = env.corpus.join("map/campaign3/P203_Onyx_Shores.map");
    if !map.is_file() {
        eprintln!("skipped: {map:?} absent");
        return;
    }
    let (mut back, doc) = env.world(&map, p203.platform);
    let issues = platform::apply(&mut back, &p203).unwrap();
    assert!(issues.is_empty(), "{issues:?}");
    assert_eq!(
        back.rts.objects.fields, ids,
        "the ids come back in the chunk's order"
    );
    for id in &ids {
        let field = back
            .rts
            .objects
            .resources
            .get(id)
            .unwrap_or_else(|| panic!("the field {id} stands in the table"));
        assert_eq!(field.kind, 0x300);
    }
    // The dump's work marks come back with the cell array (0x006E9070's `0x100`); the retail dump
    // has 89.
    let marks: Vec<Cell> = back.work_marks().collect();
    assert_eq!(marks.len(), 89, "the retail cell array's marks");
    assert!(marks.contains(&Cell::new(83, 388)), "a marked cell");
    // A capture of the restored map writes the same field list, byte for byte.
    let dump = env.capture(&back, &doc, &map, p203.platform);
    let again = dump.chunk(0x29, 0).expect("the captured field list");
    assert_eq!((again.version, &again.payload), (1, &chunk.payload));
}

/// Leaving a map (CAMPAIGN-01-24): the removal pass runs before the dump is written, so the dump
/// of the left map holds no base of the player, and the stone is free. A dump from before this
/// lane (a save that stored a base on a left map) still brings its base back for one more visit
/// (the owner's decision: nothing is cleaned while loading); leaving that map again takes it.
#[test]
fn leaving_takes_the_base_off_the_map_and_an_old_dump_keeps_it_for_one_more_visit() {
    use sf_game::figure::KIND_AVATAR;
    use sf_game::rts::construction::{building_flags, BuildingRecord};
    let Some(env) = env() else {
        eprintln!("skipped: no install or corpus");
        return;
    };
    let Some((mut world, doc, map)) = greyfell(&env) else {
        eprintln!("skipped: no 000_Greyfell.map");
        return;
    };
    let hero = world
        .spawn_figure(0, Cell::new(200, 200), 1)
        .expect("a free slot");
    world.figure_mut(hero).expect("avatar").job.task = KIND_AVATAR;
    let stone = world
        .rts
        .monuments
        .values()
        .find(|m| m.is_bindstone())
        .map(|m| m.object)
        .expect("Greyfell's bindstone");
    if let Some(m) = world.rts.monuments.get_mut(&stone) {
        m.owner = 1;
        m.power = 500;
        m.power_max = 800;
    }
    world.rts.records.insert(
        900,
        BuildingRecord {
            cell: Cell::new(280, 250),
            owner: 1,
            kind: 13,
            race: 1,
            flags: building_flags::COMPLETE,
            health: 100,
            life_current_max: 100,
            life_max: 100,
            ..BuildingRecord::default()
        },
    );
    world.rts.stocks.get_mut(1).amounts[0][usize::from(sf_game::rts::good::WOOD)] = 777;
    world.rts.power.insert(1, (3_000, 9_000));
    let worker = world
        .spawn_figure(0, Cell::new(282, 250), 1)
        .expect("a free slot");
    // A dump from before the removal pass: the avatar is kept out (the old travel took it out
    // first), the base, the stock and the stone stay in the map's image.
    let map_path = retail_map_path(&map);
    let old = platform::capture(Capture {
        world: &world,
        doc: &doc,
        database: Some(&env.database),
        player: "Grarg",
        map_path: &map_path,
        platform: 63,
        avatar: Some(hero),
        scripts: None,
        fog: None,
    })
    .unwrap();
    assert_eq!(old.stem, "000_Greyfell");

    // Leaving: the pass takes the player off the map before the dump is taken.
    let dep = world.leave_map(1, &[]).expect("the avatar leaves");
    assert!(dep.freed.contains(&hero));
    let fresh = env.capture(&world, &doc, &map, 63);
    // Apply the fresh dump to a map built afresh: no player figure, the base fallen, the stone
    // free, the slot reset.
    let (mut left, _) = env.world(&map, 63);
    let problems = platform::apply(&mut left, &fresh).unwrap();
    assert!(problems.is_empty(), "{problems:?}");
    assert!(
        left.figures().all(|(_, f)| f.owner != 1),
        "no figure of the player"
    );
    assert!(left.figure(hero).is_none() && left.figure(worker).is_none());
    assert_eq!(
        left.rts.records.get(&900).map(|r| (r.owner, r.health)),
        Some((1, 0)),
        "the building is kept as a ruin at health 0"
    );
    assert!(
        left.rts.falling.contains_key(&900),
        "its fall is still running"
    );
    assert_eq!(
        left.rts
            .monuments
            .get(&stone)
            .map(|m| (m.owner, m.power, m.power_max)),
        Some((0, 1, 1)),
        "the stone is free at the fresh power"
    );
    assert_eq!(
        left.rts.stocks.get(1).amount(0, sf_game::rts::good::WOOD),
        0
    );
    assert_eq!(
        left.rts.power.get(&1),
        Some(&(
            sf_game::rts::monument::POWER_MAX,
            sf_game::rts::monument::POWER_MAX
        ))
    );

    // An old dump (a save that stored a base on a left map): its base comes back, nothing is
    // cleaned while loading.
    let (mut back, _) = env.world(&map, 63);
    platform::apply(&mut back, &old).unwrap();
    assert_eq!(
        back.rts.records.get(&900).map(|r| (r.owner, r.health)),
        Some((1, 100)),
        "the stored base stands on the visit"
    );
    assert_eq!(
        back.rts
            .monuments
            .get(&stone)
            .map(|m| (m.owner, m.power, m.power_max)),
        Some((1, 500, 800))
    );
    assert_eq!(
        back.rts.stocks.get(1).amount(0, sf_game::rts::good::WOOD),
        777
    );
    assert_eq!(back.rts.power.get(&1), Some(&(3_000, 9_000)));
    assert!(back.figure(worker).is_some());
    // Leaving that map again takes the base off it.
    let again = back
        .spawn_figure(0, Cell::new(200, 200), 1)
        .expect("a free slot");
    back.figure_mut(again).expect("avatar").job.task = KIND_AVATAR;
    assert!(back.leave_map(1, &[]).is_some());
    assert_eq!(
        back.rts.records.get(&900).map(|r| (r.owner, r.health)),
        Some((1, 0))
    );
    assert_eq!(back.rts.monuments.get(&stone).map(|m| m.owner), Some(0));
    assert_eq!(
        back.rts.stocks.get(1).amount(0, sf_game::rts::good::WOOD),
        0
    );
    assert!(back.figure(worker).is_none());
}
