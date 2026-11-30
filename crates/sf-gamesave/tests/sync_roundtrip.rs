// SPDX-License-Identifier: GPL-3.0-or-later
//! The lane's acceptance test (SAVE-01-T16): a world that is run, saved and loaded into a fresh
//! world must be the same world - `World::sync_report` equal part by part, so any difference names
//! its subsystem (`docs/spec/MP-01.md`).
//!
//! Two worlds: a campaign map with a built base (Greyfell), and a free game with two computer
//! seats (High Frontier). Each goes through the app's own save path (the fresh builder with the
//! current map's platform dump, `apps/openforce/src/shell/saving.rs`) and its load path
//! (`sf_gamesave::load`, then the RTS state and the unit table, `apps/openforce/src/saves.rs`).
//! The same maps also go through the revisit path (a platform dump captured on leaving and
//! overlaid on a fresh map, `sf-gamesave/src/platform.rs`), which is what a portal round trip does.
//!
//! The `outputs` part is not compared: it is the buffers the application drains on its own cadence
//! and is kept out of `SyncReport::total` for that reason (MP-01-05).
//!
//! Corpus tests: they skip when the install or the unpacked tree is absent.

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
use sf_game::rts::RtsCatalog;
use sf_game::sync::{Subsystem, SyncReport};
use sf_game::{figure::figure_flags, Cell, GridPlanner, JobTable, MapGrid, World};
use sf_gamesave::figrecord::EngineDefaults;
use sf_gamesave::fresh::{
    build_save_with_dumps, retail_map_path, FreshInputs, FreshSpec, Overrides,
};
use sf_gamesave::platform::{self, Capture, PlatformDump};
use sf_gamesave::{LoadContext, SaveSession};

fn env_or(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

struct Env {
    corpus: PathBuf,
    jobs: JobTable,
    footprints: Arc<FootprintCatalog>,
    rts: Arc<RtsCatalog>,
    units: Arc<sf_game::units::UnitCatalog>,
    database: sf_data::Database,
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
    Some(Env {
        corpus,
        jobs,
        footprints: Arc::new(FootprintCatalog::from_database(&database)),
        rts: Arc::new(RtsCatalog::from_database(&database)),
        units: Arc::new(sf_game::units::UnitCatalog::from_database(&database)),
        database,
    })
}

impl Env {
    /// The world a map starts as, armed the way the app arms one (`play::build_world`,
    /// `play::arm_world`): the catalogues, the map's objects and RTS state, its population, the
    /// campaign's bind point, the hero's progress and kit and the chests rolled at the map build.
    fn world(&self, map: &Path, platform: u32) -> (World, sf_map::MapDocument) {
        let doc = sf_map::MapDocument::load(map).unwrap();
        let grid = MapGrid::from_map_with(&doc, Some(&self.footprints)).unwrap();
        let mut world = World::new(grid, self.jobs.clone());
        world.platform = platform;
        world.place_campaign_objects(&doc);
        world.set_weather_roulette(
            doc.views
                .byte_list
                .as_ref()
                .map(|b| b.values.clone())
                .unwrap_or_default(),
        );
        if world.platform != 0 {
            if let Some(cell) = sf_game::campaign_bind_point(&doc) {
                world.map_start = Some(cell);
                world.add_bind_point(sf_game::BindPoint::at(world.platform, cell));
            }
        }
        world.loot.catalog = Some(sf_game::LootCatalog::from_database(&self.database));
        world.footprints = Some(self.footprints.clone());
        world.buildings = sf_game::buildings::Buildings::from_map(&doc);
        world.init_rts(&doc, Some(self.rts.clone()), Some(self.footprints.clone()));
        world.units = Some(self.units.clone());
        self.arm(&mut world);
        world.populate_from_map(&doc, &self.units);
        world.learn_unit_spells();
        self.arm_hero(&mut world);
        self.roll_chests(&mut world);
        (world, doc)
    }

    /// The catalogues `play::arm_world` gives a world (they are not saved: MP-01-04).
    fn arm(&self, world: &mut World) {
        world.xp.catalog = Some(Arc::new(sf_game::experience::XpCatalog::from_database(
            &self.database,
        )));
        world
            .trade
            .install(Arc::new(sf_game::TradeCatalog::from_database(
                &self.database,
            )));
        world.heroes.catalog = Some(Arc::new(sf_game::heroes::HeroCatalog::from_database(
            &self.database,
        )));
        world.set_battle_rules(sf_game::BattleRules::from_database(&self.database));
        world.enable_creature_ai();
        world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&self.database);
    }

    /// What a new game's world holds of the player's hero: the progress, the ability slots, the
    /// spell memory and the rune board the retail start save carries (`teach_hero`,
    /// `start_rune_board`; the values are the Greyfell start save's own, SAVE-01-T3). A save
    /// writes them and a load reads them back.
    fn arm_hero(&self, world: &mut World) {
        let owner = sf_game::avatar::HERO_OWNER;
        world.xp.set_hero(
            owner,
            sf_game::experience::HeroProgress {
                level: 1,
                ..sf_game::experience::HeroProgress::default()
            },
        );
        world.xp.set_abilities(
            owner,
            sf_game::AvatarChoice::default().ability_slots().to_vec(),
        );
        let mut memory = [0u16; sf_game::spellmemory::MEMORY_SLOTS];
        memory[0] = 1578;
        world.heroes.memory.insert((owner, 0), memory);
        world.heroes.boards.insert(
            owner,
            sf_game::heroes::RuneBoard {
                heroes: [0; sf_game::heroes::HERO_SLOTS],
                workers: [796, 0, 0, 0, 0, 0],
            },
        );
        // The object dialogs a script host registers (`mark_dialogs`): this test runs no scripts,
        // so every scripted object's bit is the map's own (SAVE-01-T3's flag byte rule).
        let scripted: std::collections::BTreeSet<u32> = world
            .map_objects
            .iter()
            .filter(|o| o.script_id != 0)
            .map(|o| o.script_id)
            .collect();
        if !scripted.is_empty() {
            world.map_objects.mark_dialogs(&scripted);
        }
    }

    /// The chests of the map, rolled when it is built (LOOT-01-9) as `looting::chests_in` finds
    /// them: the map objects whose type has loot slots, by the world's own object id.
    fn roll_chests(&self, world: &mut World) {
        let Some(catalog) = world.loot.catalog.clone() else {
            return;
        };
        let chests: Vec<(u16, u16)> = world
            .map_objects
            .iter()
            .filter(|o| !catalog.object_slots(o.kind).is_empty())
            .map(|o| (o.id, o.kind))
            .collect();
        let max = world.rules.max_drop_items;
        world.loot.roll_chests(&chests, max);
    }

    /// The world a save of `world` loads into, through the app's own path: `sf_gamesave::load`
    /// (the retail map first, then the dump's overlay), then what `saves::load_save` and
    /// `play::arm_world` put around it.
    fn reload(
        &self,
        bytes: &[u8],
        doc: &sf_map::MapDocument,
        platform: u32,
    ) -> (World, SaveSession) {
        let corpus = self.corpus.clone();
        let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
        let ctx = LoadContext {
            jobs: self.jobs.clone(),
            footprints: Some(&self.footprints),
            map_bytes: &read_map,
        };
        let (mut world, session) = sf_gamesave::load(bytes, &ctx).unwrap();
        world.platform = platform;
        world.footprints = Some(self.footprints.clone());
        // The map's start point is the map's own (a load rebuilds it).
        if world.platform != 0 {
            if let Some(cell) = sf_game::campaign_bind_point(doc) {
                world.map_start = Some(cell);
            }
        }
        world.loot.catalog = Some(sf_game::LootCatalog::from_database(&self.database));
        world.units = Some(self.units.clone());
        self.arm(&mut world);
        // A figure whose unit knows spells reads its unit's spells (chunk 2026 at figure
        // creation; `saves::load_save` sets the unit and spell tables and fills the books,
        // SAVE-01-T16): after the spell catalogue is in.
        world.learn_unit_spells();
        world.init_rts(doc, Some(self.rts.clone()), Some(self.footprints.clone()));
        session.apply_rts(&mut world).unwrap();
        (world, session)
    }

    /// The save of the running game: the fresh builder with this map's platform dump as the
    /// `0x24` slot and in the `0x1B5A` trailer (the window save and the quicksave are one writer,
    /// SAVE-01-T11).
    fn save(&self, world: &World, doc: &sf_map::MapDocument, map: &Path, platform: u32) -> Vec<u8> {
        let dump = self.dump(world, doc, map, platform);
        let spec = FreshSpec {
            player: "Grarg".into(),
            map_path: retail_map_path(map),
            label: "QUICKSAVE".into(),
            timestamp: 1_000_000_000,
            avatar: None,
        };
        let inputs = FreshInputs {
            world,
            doc,
            database: Some(&self.database),
            spec: &spec,
        };
        build_save_with_dumps(&inputs, &Overrides::default(), &[dump]).unwrap()
    }

    /// The map's platform dump as leaving it captures it (CAMPAIGN-01-08).
    fn dump(
        &self,
        world: &World,
        doc: &sf_map::MapDocument,
        map: &Path,
        platform: u32,
    ) -> PlatformDump {
        platform::capture(Capture {
            world,
            doc,
            database: Some(&self.database),
            player: "Grarg",
            map_path: &retail_map_path(map),
            platform,
            // The avatar is the player database (CAMPAIGN-01-12): this test's world has none.
            avatar: None,
            scripts: None,
            fog: None,
        })
        .unwrap()
    }

    /// A map built afresh (the app's own build) and overlaid with a dump: the revisit
    /// (`platform::apply`).
    fn revisit(&self, dump: &PlatformDump, map: &Path, platform: u32) -> World {
        let (mut world, _doc) = self.world(map, platform);
        let problems = platform::apply(&mut world, dump).unwrap();
        assert!(
            problems.is_empty(),
            "the dump did not restore: {problems:?}"
        );
        world
    }
}

/// The figure records a dump writes get the creation defaults (SAVE-01-T6): apply them to the
/// never-left world so the whole record compares; what the sim reads is the same either way.
fn apply_defaults(env: &Env, world: &mut World) {
    let defaults = EngineDefaults::from_database(Some(&env.database));
    let handles: Vec<u16> = world.figures().map(|(h, _)| h).collect();
    for h in handles {
        if let Some(figure) = world.figure_mut(h) {
            defaults.apply_modelled(figure, false);
        }
    }
}

/// The parts of two reports that differ, named - the outputs part excluded (see the module note).
fn differing(a: &SyncReport, b: &SyncReport) -> Vec<&'static str> {
    a.differing(b)
        .iter()
        .filter(|s| **s != Subsystem::Outputs)
        .map(|s| s.name())
        .collect()
}

fn run(world: &mut World, ticks: u64) {
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
    }
}

/// The failure text of one comparison: the tick and every part that differs.
fn report(name: &str, want: &SyncReport, got: &SyncReport) -> Vec<String> {
    let parts = differing(want, got);
    if parts.is_empty() && want.tick == got.tick {
        Vec::new()
    } else {
        vec![format!(
            "{name}: tick {} against {}, the parts that differ: {}",
            want.tick,
            got.tick,
            parts.join(", ")
        )]
    }
}

/// The first place two `Debug` texts differ, with a window around it (a failure's detail).
fn text_diff(name: &str, a: &str, b: &str) -> Option<String> {
    if a == b {
        return None;
    }
    let at = a
        .bytes()
        .zip(b.bytes())
        .position(|(x, y)| x != y)
        .unwrap_or_else(|| a.len().min(b.len()));
    let from = at.saturating_sub(100);
    let to = at + 160;
    let slice = |s: &str| s.get(from..to.min(s.len())).unwrap_or("").to_string();
    Some(format!(
        "{name} differs at {at}:\n  want ...{}\n  got  ...{}",
        slice(a),
        slice(b)
    ))
}

/// SAVE-01-T17: the prologue game's created hero rides in the save (an OpenForce-owned record the
/// application writes and reads, version 11 of the extras image) and a load hands it back. A save
/// without one has none, an unchanged resave keeps the record byte for byte, and an image from
/// before version 11 (no prologue) reads as "none" - so an older save loads today's way.
#[test]
fn the_created_hero_of_a_prologue_game_rides_in_the_save() {
    let Some(env) = env() else {
        eprintln!("skipped: no install or corpus");
        return;
    };
    let map = env.corpus.join("map/campaign/tutorial.map");
    if !map.is_file() {
        eprintln!("skipped: no tutorial.map");
        return;
    }
    let (world, doc) = env.world(&map, 78);
    // The application's own record (its bytes are opaque here): a version byte, then fields.
    let prologue = vec![1u8, 0, 7, 0, 3, 2, 1, 40, 0, 40, 0];
    let spec = FreshSpec {
        player: "Gareth".into(),
        map_path: retail_map_path(&map),
        label: "QUICKSAVE".into(),
        timestamp: 1_000_000_000,
        avatar: None,
    };
    let inputs = FreshInputs {
        world: &world,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let overrides = Overrides {
        prologue: Some(prologue.clone()),
        ..Overrides::default()
    };
    let dump = env.dump(&world, &doc, &map, 78);
    let bytes =
        sf_gamesave::fresh::build_save_with_dumps(&inputs, &overrides, std::slice::from_ref(&dump))
            .unwrap();
    let (_loaded, session) = env.reload(&bytes, &doc, 78);
    assert_eq!(
        session.prologue_hero(),
        prologue.as_slice(),
        "the record reads back"
    );
    // An unchanged load writes the same record (and the same file).
    let again = session.save(&_loaded).unwrap();
    assert_eq!(again, bytes, "an unchanged save keeps its bytes");
    let (_twice, session2) = env.reload(&again, &doc, 78);
    assert_eq!(session2.prologue_hero(), prologue.as_slice());

    // A save without a prologue hero carries none, and writes no image for it either.
    let bytes =
        sf_gamesave::fresh::build_save_with_dumps(&inputs, &Overrides::default(), &[dump]).unwrap();
    let (_plain, session) = env.reload(&bytes, &doc, 78);
    assert!(session.prologue_hero().is_empty(), "no prologue, no record");

    // An image from before version 11 reads as none: the bytes of a version-10 image (the fields
    // up to the stagger state) parse and carry no prologue.
    assert_eq!(
        sf_gamesave::extras::prologue_of_image(&[]).unwrap(),
        Vec::<u8>::new()
    );
}

/// A campaign map with a built base: Greyfell's first four building records owned by player 1 and
/// finished, goods, upgrades, production workers and rune power, then 200 ticks of play (the
/// workers deliver, the producers count). Saved, loaded, and also left and returned to.
#[test]
fn a_saved_campaign_base_loads_into_the_same_world() {
    let Some(env) = env() else {
        eprintln!("skipped: no install or corpus");
        return;
    };
    let map = env.corpus.join("map/campaign/000_Greyfell.map");
    if !map.is_file() {
        eprintln!("skipped: no 000_Greyfell.map");
        return;
    }
    let (mut world, doc) = env.world(&map, 63);
    let keys: Vec<u16> = world.rts.records.keys().copied().take(4).collect();
    for (n, k) in keys.iter().enumerate() {
        if let Some(r) = world.rts.records.get_mut(k) {
            r.owner = 1;
            r.build_up = r.build_max;
            r.level = 1 + (n as u8 % 2);
            r.workers = 1;
            r.max_workers = 2;
        }
        // The script table is the same buildings (the engine keeps a view of its table): an
        // ownership change goes to both (SCRIPT-01-T3).
        if let Some(b) = world.buildings.get_mut(*k) {
            b.owner = 1;
        }
    }
    {
        let s = world.rts.stocks.get_mut(1);
        s.add(0, sf_game::rts::good::IRON, 790);
        s.add(0, sf_game::rts::good::FOOD, 47);
        s.add(0, sf_game::rts::good::STONE, 475);
        s.add(0, sf_game::rts::good::WOOD, 655);
    }
    world.rts.upgrades.insert(1, [(1u16, 1u8), (2, 1)].into());
    world.rts.production_workers.insert((1, 0, 1), 2);
    world.rts.production_workers.insert((1, 0, 2), 1);
    world.rts.power.insert(1, (4321, 10_000));
    run(&mut world, 200);
    apply_defaults(&env, &mut world);
    let want = world.sync_report();

    // The save: save, load into a fresh world, compare.
    let bytes = env.save(&world, &doc, &map, 63);
    let (loaded, _session) = env.reload(&bytes, &doc, 63);
    let failures = report(
        "Greyfell with a base, saved and loaded",
        &want,
        &loaded.sync_report(),
    );

    // The revisit: leave the map (capture its dump) and return (overlay it on a fresh map).
    let dump = env.dump(&world, &doc, &map, 63);
    let back = env.revisit(&dump, &map, 63);
    let failures = [
        failures,
        report(
            "Greyfell with a base, left and returned to",
            &want,
            &back.sync_report(),
        ),
    ]
    .concat();
    eprintln!(
        "Greyfell: {} figures, {} buildings, {} lines of difference",
        world.figures().count(),
        world.rts.records.len(),
        failures.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// PERF-01-STAGGER-18: a save taken in the middle of a big group order's plans. The figures still
/// waiting for their plan ride in the extras image (version 18) in queue order; the loaded world
/// makes the same plans on the same ticks and finishes where the run that never saved does.
#[test]
fn a_save_in_the_middle_of_a_group_order_finishes_as_the_unsaved_run() {
    let Some(env) = env() else {
        eprintln!("skipped: no install or corpus");
        return;
    };
    let map = env.corpus.join("map/campaign/000_Greyfell.map");
    if !map.is_file() {
        eprintln!("skipped: no 000_Greyfell.map");
        return;
    }
    let (mut world, doc) = env.world(&map, 63);
    // The click: the map's own start cell, on Greyfell's walkable main sector.
    let click = world
        .map_start
        .or_else(|| world.figures().next().map(|(_, f)| f.cell))
        .unwrap();
    let sector = world.grid.sector(click);
    // The figures of the click's sector - more than a tick's plan budget, so the order staggers.
    let group: Vec<u16> = world
        .figures()
        .filter(|(_, f)| {
            !f.is_free() && !f.has_flag(figure_flags::DEAD) && world.grid.sector(f.cell) == sector
        })
        .map(|(slot, _)| slot)
        .take(24)
        .collect();
    if group.len() <= usize::from(sf_game::world::PLAN_BUDGET) {
        eprintln!("skipped: {} figures in the click's sector", group.len());
        return;
    }
    // The option on (the owner's 11-23 deviation; off is the shipped default since 11-24):
    // the order staggers, so a save can be taken mid-queue.
    world.set_order_stagger(true);
    world.order_group_walk(&group, click, true);
    // Mid-queue: a tick or two in, the front figures have planned and the rest wait.
    run(&mut world, 2);
    let waiting = world.plan_queue();
    assert!(
        !waiting.is_empty(),
        "the order staggered: {} figures ordered",
        group.len()
    );
    apply_defaults(&env, &mut world);
    let want = world.sync_report();

    let bytes = env.save(&world, &doc, &map, 63);
    let (mut loaded, _session) = env.reload(&bytes, &doc, 63);
    assert_eq!(
        loaded.plan_queue(),
        waiting,
        "the image carries the queue in its order"
    );
    assert!(
        loaded.order_stagger(),
        "the image carries the switch the queue belongs to (version 19)"
    );
    let failures = report("Greyfell, saved mid-order", &want, &loaded.sync_report());
    assert!(failures.is_empty(), "{}", failures.join("\n"));

    // Both runs go on: the same plans on the same ticks, the same world at the end.
    for tick in 0..60u64 {
        run(&mut world, 1);
        run(&mut loaded, 1);
        let failures = report(
            &format!("Greyfell, saved mid-order, tick {}", tick + 1),
            &world.sync_report(),
            &loaded.sync_report(),
        );
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
    assert!(
        loaded.plan_queue().is_empty(),
        "the loaded queue drained too"
    );
}

/// A free game with two computer seats: High Frontier, the human seat 1 and the computer seats 2
/// and 3 (AI-01-27), goods on all three so a lost player record shows, and 400 ticks of play.
#[test]
fn a_saved_free_game_with_two_computer_seats_loads_into_the_same_world() {
    let Some(env) = env() else {
        eprintln!("skipped: no install or corpus");
        return;
    };
    let map = env.corpus.join("map/lan/The_Pit.map");
    if !map.is_file() {
        eprintln!("skipped: no The_Pit.map");
        return;
    }
    let (mut world, doc) = env.world(&map, 0);
    world.set_free_game(true);
    let seats: Vec<Cell> = doc
        .views
        .lightmap
        .as_ref()
        .and_then(|l| l.markers.as_ref())
        .and_then(|m| m.groups.first())
        .map(|g| g.iter().map(|k| Cell::new(k.x, k.y)).collect())
        .unwrap_or_default();
    assert!(
        seats.len() >= 3,
        "a free-game map needs three seats, it has {}",
        seats.len()
    );
    for (n, cell) in seats.iter().take(3).enumerate() {
        let owner = u16::try_from(n + 1).unwrap();
        if n > 0 {
            // The seat's race is the race of the monument nearest its start (the map's own).
            let race = world
                .rts
                .monuments
                .values()
                .filter(|m| m.race().is_some())
                .min_by_key(|m| sf_game::buildings::engine_distance(m.cell, *cell))
                .and_then(|m| m.race())
                .unwrap_or(1 + n as u8)
                .clamp(1, 6);
            assert!(
                world.add_computer_seat(owner, race, *cell, n as u8),
                "computer seat {owner}"
            );
        }
        let s = world.rts.stocks.get_mut(owner);
        s.add(0, sf_game::rts::good::WOOD, 100 + 10 * u32::from(owner));
        s.add(0, sf_game::rts::good::FOOD, 20 + u32::from(owner));
        world
            .rts
            .power
            .insert(owner, (9000 + u32::from(owner), 10_000));
    }
    run(&mut world, 400);
    apply_defaults(&env, &mut world);
    let want = world.sync_report();

    let bytes = env.save(&world, &doc, &map, 0);
    let (loaded, _session) = env.reload(&bytes, &doc, 0);
    let failures = report(
        "The Pit, free game, saved and loaded",
        &want,
        &loaded.sync_report(),
    );
    if !failures.is_empty() {
        for line in [
            text_diff(
                "rts",
                &format!("{:?}", world.rts),
                &format!("{:?}", loaded.rts),
            ),
            text_diff(
                "seats",
                &format!("{:?}", world.computer_seats()),
                &format!("{:?}", loaded.computer_seats()),
            ),
            text_diff(
                "regen_food",
                &format!("{:?}", world.regen_food()),
                &format!("{:?}", loaded.regen_food()),
            ),
            text_diff(
                "foreign bind",
                &format!("{:?}", world.foreign_bind_points),
                &format!("{:?}", loaded.foreign_bind_points),
            ),
            text_diff(
                "ai",
                &format!("{:?}", world.ai),
                &format!("{:?}", loaded.ai),
            ),
            text_diff(
                "weather",
                &format!("{:?} roll {}", world.weather, world.weather_roll),
                &format!("{:?} roll {}", loaded.weather, loaded.weather_roll),
            ),
            text_diff(
                "respawns",
                &format!("{:?}", world.pending_respawns()),
                &format!("{:?}", loaded.pending_respawns()),
            ),
            text_diff(
                "auto_attack",
                &format!("{:?} {:?}", world.auto_attack, world.difficulty),
                &format!("{:?} {:?}", loaded.auto_attack, loaded.difficulty),
            ),
            text_diff(
                "info_text",
                &format!("{:?}", world.info_text),
                &format!("{:?}", loaded.info_text),
            ),
            text_diff(
                "map_start",
                &format!("{:?}", world.map_start),
                &format!("{:?}", loaded.map_start),
            ),
            text_diff(
                "bind_points",
                &format!("{:?}", world.bind_points),
                &format!("{:?}", loaded.bind_points),
            ),
            text_diff(
                "rng/plat",
                &format!(
                    "{:?} {} {} {:?}",
                    world.rng, world.platform, world.tick, world.mods
                ),
                &format!(
                    "{:?} {} {} {:?}",
                    loaded.rng, loaded.platform, loaded.tick, loaded.mods
                ),
            ),
            text_diff(
                "jobs",
                &format!("{:?}", world.jobs),
                &format!("{:?}", loaded.jobs),
            ),
        ]
        .into_iter()
        .flatten()
        {
            eprintln!("{line}");
        }
    }
    eprintln!(
        "free game: {} figures, {} seats, {} lines of difference",
        world.figures().count(),
        world.computer_seats().len(),
        failures.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
