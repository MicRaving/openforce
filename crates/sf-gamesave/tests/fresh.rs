// SPDX-License-Identifier: GPL-3.0-or-later
//! A save for a world with no source save (SAVE-01-T3): built from the retail Greyfell map, read
//! back by our loader into an equal world, and compared chunk by chunk with the T-001 start save.
//!
//! Needs the install (`SPELLFORCE_INSTALL`) and the unpacked corpus (`SPELLFORCE_CORPUS`); the
//! comparison also needs the T-001 start save under `target/rig/saves/T-001`. Each part skips
//! when its input is absent. Writes only into a temporary directory.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_assets::DesDocument;
use sf_game::footprint::FootprintCatalog;
use sf_game::savegame::same_state;
use sf_game::units::UnitCatalog;
use sf_game::{Cell, JobTable, MapGrid, World};
use sf_gamesave::figrecord::{EngineDefaults, KIND_AVATAR, KIND_MERCHANT, KIND_UNIT};
use sf_gamesave::fresh::{
    build_save, compare_saves, retail_map_path, ChunkVerdict, FreshInputs, FreshSpec, Overrides,
};
use sf_gamesave::LoadContext;
use sf_map::MapDocument;

const MAIN: &str = r"D:\spellforce_reconstruction\Rust";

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
    catalog: FootprintCatalog,
    units: UnitCatalog,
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
    let catalog = FootprintCatalog::from_database(&database);
    let units = UnitCatalog::from_database(&database);
    Some(Env {
        corpus,
        jobs,
        database,
        catalog,
        units,
    })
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

/// The world a fresh Greyfell game starts with: the map's figures and the hero on the start point.
fn fresh_world(env: &Env, doc: &MapDocument) -> (World, u16) {
    let grid = MapGrid::from_map_with(doc, Some(&env.catalog)).unwrap();
    let mut world = World::new(grid, env.jobs.clone());
    // The map's weather roulette (chunk `0x2C`, RENDER-03-19), as the app's own world build sets
    // it (`play::world::build_world`): the scheduler consumes its roll byte against these weights.
    world.set_weather_roulette(
        doc.views
            .byte_list
            .as_ref()
            .map(|b| b.values.clone())
            .unwrap_or_default(),
    );
    world.populate_from_map(doc, &env.units);
    let start = doc.views.start_points.first().unwrap();
    let hero = world
        .spawn_figure(0, Cell::new(start.w0, start.w1), 1)
        .unwrap();
    // The player's statistics record, as the app's start writes it (SAVE-01-T27: the engine's
    // placement 0x006BA730; the retail start save holds the human's lobby team 100).
    world.start_player_stats(1);
    (world, hero)
}

fn spec(hero: u16) -> FreshSpec {
    FreshSpec {
        player: "Grarg".into(),
        map_path: retail_map_path(Path::new("x/map/Campaign/000_Greyfell.map")),
        label: "000_Greyfell start".into(),
        timestamp: 1_000_000_000,
        avatar: Some(hero),
    }
}

fn context<'a>(env: &'a Env, read_map: &'a dyn Fn(&str) -> Option<Vec<u8>>) -> LoadContext<'a> {
    LoadContext {
        jobs: env.jobs.clone(),
        footprints: Some(&env.catalog),
        map_bytes: read_map,
    }
}

fn greyfell() -> Option<(Env, MapDocument)> {
    let env = env()?;
    let map = env.corpus.join("map/Campaign/000_Greyfell.map");
    let doc = MapDocument::load(&map).ok()?;
    Some((env, doc))
}

#[test]
fn a_fresh_save_loads_back_into_an_equal_world() {
    let Some((env, doc)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let (mut world, hero) = fresh_world(&env, &doc);
    for _ in 0..3 {
        world.tick += 1;
    }
    let spec = spec(hero);
    let inputs = FreshInputs {
        world: &world,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let bytes = build_save(&inputs, &Overrides::default()).unwrap();

    // The temp directory: write the file the way the app does and read it from there.
    let dir = std::env::temp_dir().join(format!("sf-gamesave-fresh-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("Grarg~QUICKSAVE.sav");
    std::fs::write(&file, &bytes).unwrap();

    let corpus = env.corpus.clone();
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = context(&env, &read_map);
    let (loaded, session) = sf_gamesave::load_file(&file, &ctx).unwrap();
    // The save fills the fields the world leaves at zero with the engine's creation values
    // (SAVE-01-T6); the loaded world has them, and is otherwise the world.
    let defaults = EngineDefaults::from_database(Some(&env.database));
    let handles: Vec<u16> = world.figures().map(|(h, _)| h).collect();
    for h in handles {
        let f = world.figure_mut(h).unwrap();
        defaults.apply_modelled(f, h == hero);
    }
    assert!(same_state(&world, &loaded), "the loaded world differs");
    assert_eq!(session.dump_name(), "000_Greyfell.sav");
    assert_eq!(session.map_path(), "map\\Campaign\\000_Greyfell.map");

    // Saving the loaded world through the edit path gives the file back, byte for byte.
    let again = session.save(&loaded).unwrap();
    assert_eq!(again, bytes);
    let _ = std::fs::remove_dir_all(&dir);
    // And the container is what the reader of the original expects: raw outer chunks, a dump
    // and DB.sav, slots contiguous from 0, one 0x1B5A.
    let parsed = sf_save::SaveFile::parse(&bytes).unwrap();
    let ids: Vec<(u16, u16)> = parsed.chunks.iter().map(|c| (c.base_id, c.slot)).collect();
    assert_eq!(
        ids,
        vec![(0x1C, 0), (0x2F, 0), (0x24, 0), (0x24, 1), (0x1B5A, 0)]
    );
    assert_eq!(parsed.dump_names(), vec!["000_Greyfell.sav", "DB.sav"]);
}

/// SAVE-01-63/-81 (rules174): the avatar-type word (`+0xD2`) of a fresh save comes from the
/// world (3/4/7 by campaign slot, 7 for an imported hero), the `0x817` page is keyed by it, and
/// a load reads it back from the hero block.
#[test]
fn the_hero_blocks_avatar_type_word_is_written_and_read_back() {
    let Some((env, doc)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let (mut world, hero) = fresh_world(&env, &doc);
    world.avatar_type = 7;
    let spec = spec(hero);
    let inputs = FreshInputs {
        world: &world,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let bytes = build_save(&inputs, &Overrides::default()).unwrap();
    let parsed = sf_save::SaveFile::parse(&bytes).unwrap();
    let db = parsed.dump("DB.sav").unwrap();
    let block = &db.chunk(0x07D0, 0).unwrap().payload;
    assert_eq!(
        i16::from_le_bytes([block[0xD2], block[0xD3]]),
        7,
        "the hero block's +0xD2 is the world's avatar type"
    );
    let page = &db
        .chunk(sf_gamesave::dbpages::INDEX_CHUNK, 0)
        .unwrap()
        .payload;
    assert_eq!(
        u16::from_le_bytes([page[4], page[5]]),
        7,
        "the 0x817 page is keyed by the block's word"
    );
    let dir = std::env::temp_dir().join(format!("sf-gamesave-type-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("Grarg~QUICKSAVE.sav");
    std::fs::write(&file, &bytes).unwrap();
    let corpus = env.corpus.clone();
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = context(&env, &read_map);
    let (loaded, _) = sf_gamesave::load_file(&file, &ctx).unwrap();
    assert_eq!(loaded.avatar_type, 7, "the load reads the block's word");
    let _ = std::fs::remove_dir_all(&dir);
}

/// WORLD-01-6 / CORE-01-14: the bindstone option word is chunk 9's (bytes 11..15):
/// a world with the bullets on saves it, loads it back and resaves the same bytes, and the same
/// save with the word cleared - what every earlier build wrote - loads with them off.
#[test]
fn the_bindstone_option_word_saves_and_loads_in_the_clock_chunk() {
    let Some((env, doc)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let (mut world, hero) = fresh_world(&env, &doc);
    let spec = spec(hero);
    let build = |world: &World| {
        let inputs = FreshInputs {
            world,
            doc: &doc,
            database: Some(&env.database),
            spec: &spec,
        };
        build_save(&inputs, &Overrides::default()).unwrap()
    };
    let word = |bytes: &[u8]| {
        let file = sf_save::SaveFile::parse(bytes).unwrap();
        let dump = file.dump("000_Greyfell.sav").unwrap();
        let clock = dump.chunk(0x09, 0).unwrap();
        sf_game::savegame::read_clock_option(&clock.payload)
    };
    let dir = std::env::temp_dir().join(format!("sf-gamesave-option-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let corpus = env.corpus.clone();
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = context(&env, &read_map);
    for on in [false, true] {
        world.set_monument_bullets(on);
        let bytes = build(&world);
        assert_eq!(word(&bytes), u32::from(on));
        let file = dir.join(format!("Grarg~OPTION{}.sav", u8::from(on)));
        std::fs::write(&file, &bytes).unwrap();
        let (loaded, session) = sf_gamesave::load_file(&file, &ctx).unwrap();
        assert_eq!(loaded.monument_bullets(), on);
        let again = session.save(&loaded).unwrap();
        assert_eq!(again, bytes, "an unchanged resave keeps every byte");
        // The session's own writer carries a change of the word too.
        let mut flipped = loaded;
        flipped.set_monument_bullets(!on);
        assert_eq!(word(&session.save(&flipped).unwrap()), u32::from(!on));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// CAM-01-10: the fresh writer carries the host's live camera in dump chunk `0xFA1`, the loader
/// hands the same block back, and a writer without a camera keeps the retail start save's block —
/// a save from before the live view was written loads as it did.
#[test]
fn a_fresh_save_carries_the_live_camera_and_a_save_from_before_still_loads() {
    let Some((env, doc)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let (world, hero) = fresh_world(&env, &doc);
    let spec = spec(hero);
    let inputs = FreshInputs {
        world: &world,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let view = sf_gamesave::camera::CameraSave::Standard {
        target: [123.5, 456.25, 0.0],
        yaw: 1.2,
        roll: 0.0,
        step: 3,
    };
    let overrides = Overrides {
        camera: Some(view.encode()),
        ..Overrides::default()
    };
    let bytes = build_save(&inputs, &overrides).unwrap();
    // The writer with no camera (every save OpenForce wrote before the live view) still writes the
    // retail start save's block.
    let old = build_save(&inputs, &Overrides::default()).unwrap();
    let old_file = sf_save::SaveFile::parse(&old).unwrap();
    let old_dump = old_file.dump("000_Greyfell.sav").unwrap();
    let old_block = old_dump.chunk(sf_gamesave::camera::CHUNK, 0).unwrap();
    let old_view = sf_gamesave::camera::CameraSave::decode(&old_block.payload)
        .expect("the default block is a standard view");
    assert!(matches!(
        old_view,
        sf_gamesave::camera::CameraSave::Standard { step: 2, .. }
    ));

    let dir = std::env::temp_dir().join(format!("sf-gamesave-camera-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let corpus = env.corpus.clone();
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = context(&env, &read_map);
    for (name, source, expected) in [
        ("Grarg~CAM.sav", bytes, Some(view)),
        ("Grarg~OLD.sav", old, Some(old_view)),
    ] {
        let file = dir.join(name);
        std::fs::write(&file, &source).unwrap();
        let (_, session) = sf_gamesave::load_file(&file, &ctx).unwrap();
        let block = session
            .camera_block()
            .expect("the dump carries chunk 0xFA1");
        assert_eq!(sf_gamesave::camera::CameraSave::decode(block), expected);
        // The fresh writer's block is the view's exact bytes; the old save's is its own.
        if expected == Some(view) {
            assert_eq!(block, view.encode().as_slice());
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_avatar_keeps_its_face_and_its_sex_through_a_save() {
    // The creation screen's choices: a head id and the female figure. Both live in data the save
    // carries - the hero block's head word (`+0x9F`, copied into the avatar's record `+180`) and
    // the record's creation flag 0x800 (FIG-STAT-07, SAVE-01-17) - so the load reads them back.
    let Some((env, doc)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let (mut world, hero) = fresh_world(&env, &doc);
    world.avatar_head = 7;
    if let Some(figure) = world.figure_mut(hero) {
        figure.flags |= sf_game::figure::figure_flags::FEMALE;
    }
    let spec = spec(hero);
    let inputs = FreshInputs {
        world: &world,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let bytes = build_save(&inputs, &Overrides::default()).unwrap();
    let dir = std::env::temp_dir().join(format!("sf-gamesave-face-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("Grarg~QUICKSAVE.sav");
    std::fs::write(&file, &bytes).unwrap();
    let corpus = env.corpus.clone();
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = context(&env, &read_map);
    let (loaded, _session) = sf_gamesave::load_file(&file, &ctx).unwrap();
    assert_eq!(
        loaded.avatar_head, 7,
        "the head word the avatar's figure record carries at +180"
    );
    assert!(
        loaded.avatar_female(),
        "the avatar figure's creation FEMALE flag (0x800)"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_fresh_save_compared_with_the_t001_start_save() {
    let Some((env, doc)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let Ok(reference) = std::fs::read(
        rig("saves")
            .join("T-001")
            .join("Grarg~000_Greyfell start.sav"),
    ) else {
        println!("skip: the T-001 start save is absent");
        return;
    };
    let (world, hero) = fresh_world(&env, &doc);
    let spec = spec(hero);
    let inputs = FreshInputs {
        world: &world,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let bytes = build_save(&inputs, &Overrides::default()).unwrap();
    // OPENFORCE_FRESH_OUT=<dir>: keep the written file there for inspection.
    if let Some(dir) = std::env::var_os("OPENFORCE_FRESH_OUT").filter(|v| !v.is_empty()) {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(Path::new(&dir).join("fresh.sav"), &bytes).unwrap();
    }
    let rows = compare_saves(&bytes, &reference).unwrap();
    // Chunks whose bytes differ because the start save is a game 1,338 steps old.
    const STATE: &[u16] = &[
        0x2F, 0x1A, 0x12, 0x18, 0x10, 0x09, 0x0F, 0x15, 0x08, 0x2B, 0x34, 0x0FA2, 0x07D0, 0x0BB8,
        0x13, 0x39, 0x080C, 0x33,
    ];
    // Chunks whose content is not derived (written empty, zero or by another lane).
    const NOT_DERIVED: &[u16] = &[0x31, 0x0A, 0x1770, 0x07F5, 0x0812, 0x816];
    let (mut same, mut state, mut open, mut unexpected, mut missing, mut extra) =
        (0, 0, 0, 0, 0, 0);
    let mut table = Vec::new();
    for r in &rows {
        let what = match &r.verdict {
            ChunkVerdict::Identical => {
                same += 1;
                "identical".to_string()
            }
            ChunkVerdict::Differs {
                ours,
                theirs,
                first_diff,
                differing,
            } => {
                let class = if NOT_DERIVED.contains(&r.id) {
                    open += 1;
                    "not derived"
                } else if STATE.contains(&r.id) {
                    state += 1;
                    "differs by game state"
                } else {
                    unexpected += 1;
                    "UNEXPECTED"
                };
                table.push(format!("{:04X} {class}", r.id));
                format!("{class}: ours {ours} B, start {theirs} B, first diff @{first_diff}, {differing} bytes differ")
            }
            ChunkVerdict::Missing { theirs } => {
                missing += 1;
                format!("MISSING (start {theirs} B)")
            }
            ChunkVerdict::Extra { ours } => {
                extra += 1;
                format!("extra ({ours} B)")
            }
        };
        println!(
            "{:<18} {:04X} s{} v{:<2} {what}",
            r.container, r.id, r.slot, r.version
        );
    }
    println!(
        "identical {same}, differs by state {state}, not derived {open}, unexpected {unexpected}, missing {missing}, extra {extra}"
    );
    assert_eq!(missing, 0, "chunks the start save has and ours lacks");
    assert_eq!(extra, 0, "chunks ours has and the start save lacks");
    assert_eq!(
        unexpected, 0,
        "a chunk differs for a reason not in the table"
    );
}

/// The derived chunks, built for a world at the start save's step (1,338), equal the start
/// save's bytes: the regrowth fractions, the merchants and the markers; the regrowth counter in
/// the header of `0x12` is the start save's 462.
#[test]
fn derived_chunks_match_the_start_save_at_its_step() {
    let Some((env, doc)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let Ok(reference) = std::fs::read(
        rig("saves")
            .join("T-001")
            .join("Grarg~000_Greyfell start.sav"),
    ) else {
        println!("skip: the T-001 start save is absent");
        return;
    };
    let (mut world, hero) = fresh_world(&env, &doc);
    world.tick = 1338;
    let spec = spec(hero);
    let inputs = FreshInputs {
        world: &world,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let bytes = build_save(&inputs, &Overrides::default()).unwrap();
    let rows = compare_saves(&bytes, &reference).unwrap();
    for (container, id) in [
        ("000_Greyfell.sav", 0x13u16),
        ("DB.sav", 0x7F9),
        ("DB.sav", 0x7FA),
    ] {
        let row = rows
            .iter()
            .find(|r| r.container == container && r.id == id)
            .unwrap();
        assert_eq!(row.verdict, ChunkVerdict::Identical, "{container} {id:04X}");
    }
    let chunks = sf_gamesave::fresh::dump_chunks(&inputs).unwrap();
    let objects = chunks.iter().find(|c| c.id == 0x12).unwrap();
    assert_eq!(&objects.payload[6..8], &462u16.to_le_bytes());
}

/// One `0x33` slot record: object id, capacity byte, and the slot cells `(x, y, side)`.
type Slot = (u16, u8, Vec<(u16, u16, u8)>);

fn parse_slots(p: &[u8]) -> Vec<Slot> {
    let u16_at = |o: usize| u16::from_le_bytes([p[o], p[o + 1]]);
    let n = u16_at(0);
    let mut o = 2;
    let mut out = Vec::new();
    for _ in 0..n {
        let id = u16_at(o);
        let capacity = p[o + 4];
        o += 2 + 2 + 1 + 7 * 2 + 4;
        let bytes = usize::from(u16_at(o));
        o += 2 + bytes;
        let words = usize::from(u16_at(o));
        o += 2 + 2 * words;
        let cells = usize::from(u16_at(o));
        o += 2;
        let list = (0..cells)
            .map(|k| {
                let c = o + 7 * k;
                (u16_at(c), u16_at(c + 2), p[c + 4])
            })
            .collect();
        o += 7 * cells;
        out.push((id, capacity, list));
    }
    assert_eq!(o, p.len(), "the slot chunk closes exactly");
    out
}

/// `0x33` (SAVE-01-T5): one slot record per special object. The original's loader reads a count
/// first, so the chunk is never empty; the slot cells around each special equal the start save's
/// (they are fixed when the map places the special).
#[test]
fn special_slots_match_the_start_save() {
    let Some((env, doc)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let Ok(reference) = std::fs::read(
        rig("saves")
            .join("T-001")
            .join("Grarg~000_Greyfell start.sav"),
    ) else {
        println!("skip: the T-001 start save is absent");
        return;
    };
    let (world, hero) = fresh_world(&env, &doc);
    let spec = spec(hero);
    let inputs = FreshInputs {
        world: &world,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let chunks = sf_gamesave::fresh::dump_chunks(&inputs).unwrap();
    let ours = parse_slots(&chunks.iter().find(|c| c.id == 0x33).unwrap().payload);
    let file = sf_save::SaveFile::parse(&reference).unwrap();
    let dump = file.dump("000_Greyfell.sav").unwrap();
    let theirs = parse_slots(&dump.chunk(0x33, 0).unwrap().payload);
    assert_eq!(ours.len(), 4);
    assert_eq!(ours, theirs);
}

fn figure_stream(save: &[u8]) -> sf_game::savegame::FigureStream {
    let file = sf_save::SaveFile::parse(save).unwrap();
    let dump = file.dump("000_Greyfell.sav").unwrap();
    sf_game::savegame::FigureStream::parse(&dump.chunk(0x10, 0).unwrap().payload).unwrap()
}

/// SAVE-01-T6: the figure-record fields the world does not model are written with the engine's
/// creation values. Against the T-001 start save, on every figure standing in the same slot with
/// the same unit: head, scale, creo row, ability slots, the first action entry, the figure kind
/// and "no action" in the three job records; and the avatar's record carries kind 10, clan 28,
/// its hero block's head and ability slots, scale 100 and creo 0.
#[test]
fn engine_fields_match_the_start_save() {
    let Some((env, doc)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let Ok(reference) = std::fs::read(
        rig("saves")
            .join("T-001")
            .join("Grarg~000_Greyfell start.sav"),
    ) else {
        println!("skip: the T-001 start save is absent");
        return;
    };
    let (world, hero) = fresh_world(&env, &doc);
    let spec = spec(hero);
    let inputs = FreshInputs {
        world: &world,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let ours = figure_stream(&build_save(&inputs, &Overrides::default()).unwrap());
    let theirs = figure_stream(&reference);
    let u16_at = |r: &[u8], o: usize| u16::from_le_bytes([r[o], r[o + 1]]);

    // The avatar (the start save's slot 167; ours is the world's hero handle).
    let a = &ours.records[&hero].image;
    let b = &theirs.records[&167].image;
    assert_eq!(u16_at(b, 38), 0);
    for (what, range) in [
        ("head", 180..182),
        ("actions", 182..362),
        ("abilities", 362..392),
        ("clan", 509..510),
        ("scale", 515..517),
        ("creo", 518..520),
        ("kind", 523..524),
        ("job action", 535..537),
        ("next action", 587..589),
        ("previous action", 639..641),
    ] {
        assert_eq!(a[range.clone()], b[range], "avatar {what}");
    }
    assert_eq!(a[523], KIND_AVATAR);

    // The map's figures.
    let (mut matched, mut kinds) = (0, [0usize; 3]);
    let mut first_action_differs = Vec::new();
    let mut later_actions_differ = std::collections::BTreeSet::new();
    // Handles differ (the start save has two tower crews first and the scripts' spawns later), so
    // a figure is matched with a start-save figure of the same unit: every field checked here
    // follows from the unit.
    let mut by_unit: std::collections::BTreeMap<u16, &sf_game::savegame::SavedFigure> =
        std::collections::BTreeMap::new();
    for (h, r) in &theirs.records {
        if *h != 167 {
            by_unit.entry(u16_at(&r.image, 38)).or_insert(r);
        }
    }
    for (h, o) in &ours.records {
        let Some(r) = by_unit.get(&u16_at(&o.image, 38)) else {
            continue;
        };
        let (a, b) = (&o.image, &r.image);
        if *h == hero {
            continue;
        }
        matched += 1;
        let unit = u16_at(b, 38);
        assert_eq!(u16_at(a, 180), u16_at(b, 180), "head of {h} (unit {unit})");
        assert_eq!(u16_at(a, 515), u16_at(b, 515), "scale of {h} (unit {unit})");
        assert_eq!(u16_at(a, 518), u16_at(b, 518), "creo of {h} (unit {unit})");
        assert_eq!(a[362..392], b[362..392], "abilities of {h} (unit {unit})");
        assert_eq!(a[523], b[523], "kind of {h} (unit {unit})");
        for job in [535, 587, 639] {
            assert_eq!(u16_at(a, job), u16_at(b, job), "job action of {h}");
        }
        if a[182..194] != b[182..194] {
            first_action_differs.push(unit);
        }
        if a[194..362] != b[194..362] {
            // The later entries are the unit's spells and special attacks: not derived.
            later_actions_differ.insert(unit);
        }
        match a[523] {
            KIND_UNIT => kinds[0] += 1,
            KIND_MERCHANT => kinds[1] += 1,
            _ => kinds[2] += 1,
        }
    }
    println!(
        "matched {matched}: kind 11 {}, kind 17 {}, other {}; first action differs on units {first_action_differs:?}; later actions not derived for units {later_actions_differ:?}",
        kinds[0], kinds[1], kinds[2]
    );
    assert!(matched >= 100, "only {matched} figures matched");
    assert_eq!(kinds[1], 13, "the start save's thirteen merchants");
    assert!(first_action_differs.is_empty());
}

/// A new game's save carries the world's deposits (RTS-01-16): a stone and an iron vein worked,
/// a tree used up and listed for regrowth, two regrowth periods; the save loads back into the
/// same deposits, regrowth fractions, counter and tree list.
#[test]
fn a_fresh_save_carries_the_world_s_deposits() {
    let Some((env, doc)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let (mut world, hero) = fresh_world(&env, &doc);
    let rts = std::sync::Arc::new(sf_game::rts::RtsCatalog::from_database(&env.database));
    let footprints = std::sync::Arc::new(env.catalog.clone());
    world.init_rts(&doc, Some(rts.clone()), Some(footprints.clone()));
    // Greyfell's stone 1110 (400), iron 1556 (100) and tree 1122 (0x205, 80).
    world.rts.objects.take(1110, 50);
    world.rts.objects.take(1556, 30);
    world.rts.objects.take(1122, 80);
    world.cut_down(1122);
    for _ in 0..1200 {
        world.tick += 1;
        world.rts.objects.regrowth_step();
    }
    assert_eq!(world.rts.objects.resources[&1110].amount, 358);
    assert_eq!(world.rts.objects.resources[&1556].amount, 72);
    assert_eq!(world.rts.objects.trees.len(), 1);
    let spec = spec(hero);
    let inputs = FreshInputs {
        world: &world,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let bytes = build_save(&inputs, &Overrides::default()).unwrap();
    let corpus = env.corpus.clone();
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = context(&env, &read_map);
    let (mut loaded, session) = sf_gamesave::load(&bytes, &ctx).unwrap();
    loaded.init_rts(&doc, Some(rts), Some(footprints));
    session.apply_rts(&mut loaded).unwrap();
    let (a, b) = (&world.rts.objects, &loaded.rts.objects);
    assert_eq!(a.resources, b.resources, "the deposits");
    assert_eq!(a.trees, b.trees, "the tree list");
    assert_eq!(a.regrowth_countdown, b.regrowth_countdown);
    assert_eq!(a.used, b.used, "the object ids");
    assert!(
        !b.resources.contains_key(&1122),
        "the cut tree is out of the table"
    );
}

/// Round 23 (`monumentdata23`): a fresh save's `0x12` row for a special carries the bounding box
/// of its **rotated solid footprint** around the anchor, as the engine's writer does — not the
/// old constant (11x11 for every monument, an 8-face step for a bindstone). The expected rects
/// are the owner's retail six-race save (`MicRaving~027_sharrowdale.sav`, dump
/// `027_sharrowdale.sav`), the engine's own rows for this map: 7x7 for the 0x306 at 29 degrees,
/// 11x11 for the 0x303 at 319, 9x8 for the 0x309 at 0, a 1x2 for the 0x301 at 65. The corpus test
/// `sf-game/tests/monument_data.rs` proves the rule on ten of that save's rows.
#[test]
fn a_special_rows_rect_is_its_footprints_rotated_bbox() {
    let Some(env) = env() else {
        println!("skip: install or corpus absent");
        return;
    };
    let map = env.corpus.join("map/campaign/027_sharrowdale.map");
    if !map.is_file() {
        println!("skip: 027_sharrowdale.map absent");
        return;
    }
    let doc = MapDocument::load(&map).unwrap();
    let (world, hero) = fresh_world(&env, &doc);
    let spec = spec(hero);
    let inputs = FreshInputs {
        world: &world,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let chunks = sf_gamesave::fresh::dump_chunks(&inputs).unwrap();
    let rows = &chunks.iter().find(|c| c.id == 0x12).unwrap().payload;
    let mut specials: Vec<(u16, u16, u16, [u16; 4])> = Vec::new();
    let mut at = 8usize;
    while at + 21 <= rows.len() {
        let word = |k: usize| u16::from_le_bytes([rows[at + k], rows[at + k + 1]]);
        let (kind, x, y) = (word(2), word(4), word(6));
        if kind == 0x301 || (0x303..=0x309).contains(&kind) {
            let mut rect = [0u16; 4];
            for (i, slot) in rect.iter_mut().enumerate() {
                *slot = u16::from_le_bytes([rows[at + 13 + 2 * i], rows[at + 14 + 2 * i]]);
            }
            specials.push((kind, x, y, rect));
        }
        at += 21;
    }
    assert_eq!(
        specials,
        vec![
            (0x306, 80, 201, [77, 198, 83, 204]),
            (0x308, 157, 191, [155, 189, 160, 194]),
            (0x307, 78, 109, [73, 104, 81, 112]),
            (0x303, 446, 180, [441, 175, 451, 185]),
            (0x305, 302, 229, [298, 226, 304, 232]),
            (0x304, 374, 268, [371, 266, 377, 271]),
            (0x309, 154, 282, [150, 279, 158, 286]),
            (0x301, 390, 217, [390, 217, 390, 218]),
            (0x301, 172, 250, [172, 250, 173, 250]),
            (0x309, 410, 342, [406, 338, 414, 346]),
            (0x301, 73, 154, [73, 154, 74, 154]),
            (0x301, 287, 374, [287, 374, 288, 374]),
        ],
        "the special rows' rects are the retail save's"
    );
}

/// RTS-01-14/-23: the fields a farmer sowed and the work mark on a field's cell (0x100) ride in a
/// new game's save - the object manager's list (chunk 0x29 v1: `u16` ids in sowing order,
/// 0x0071DB20), the object table row with its amount and size, and the cell array - and the
/// reloaded world holds both and writes the same file again. The list is left in a non-id order,
/// as a removal and a reuse can leave the engine's vector, so the chunk proves the order is the
/// vector's and not a sort.
#[test]
fn a_sown_field_and_its_work_mark_survive_a_fresh_save() {
    let Some((env, doc)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let (mut world, hero) = fresh_world(&env, &doc);
    let rts = std::sync::Arc::new(sf_game::rts::RtsCatalog::from_database(&env.database));
    let footprints = std::sync::Arc::new(env.catalog.clone());
    world.init_rts(&doc, Some(rts.clone()), Some(footprints.clone()));
    // Two free cells near the start point (no object, no deposit, on the map).
    let start = doc.views.start_points.first().unwrap();
    let mut cells: Vec<Cell> = Vec::new();
    'outer: for r in 1..60u16 {
        for (dx, dy) in [(r, 0u16), (0, r), (r, r)] {
            let cell = Cell::new(start.w0 + dx, start.w1 + dy);
            if world.grid.cell(cell).is_none()
                || world.grid.flags(cell) & sf_game::map::cell_flags::OBJECT != 0
                || world.rts.objects.resources.values().any(|o| o.cell == cell)
            {
                continue;
            }
            cells.push(cell);
            if cells.len() == 2 {
                break 'outer;
            }
        }
    }
    assert_eq!(cells.len(), 2, "two free cells near the start");
    let first = world.sow_field(0x300, cells[0]).expect("a free cell");
    let second = world.sow_field(0x300, cells[1]).expect("a free cell");
    // The harvest walk's work mark on the second field's cell (0x006E9070 sets, 0x006E8E00
    // clears): the cell flag is part of the save's cell array.
    world.mark_work(cells[1]);
    world.rts.objects.fields = vec![second, first];

    let spec = spec(hero);
    let inputs = FreshInputs {
        world: &world,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let bytes = build_save(&inputs, &Overrides::default()).unwrap();
    // The chunk is the engine's: raw u16 ids, no header, in the vector's order.
    let file = sf_save::SaveFile::parse(&bytes).unwrap();
    let dump = file.dump("000_Greyfell.sav").unwrap();
    let chunk = dump.chunk(0x29, 0).expect("the field list chunk");
    assert_eq!(chunk.version, 1);
    let want: Vec<u8> = [second, first]
        .iter()
        .flat_map(|id| id.to_le_bytes())
        .collect();
    assert_eq!(chunk.payload, want, "the field list, in sowing order");

    let corpus = env.corpus.clone();
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = context(&env, &read_map);
    let (mut loaded, session) = sf_gamesave::load(&bytes, &ctx).unwrap();
    loaded.init_rts(&doc, Some(rts), Some(footprints));
    session.apply_rts(&mut loaded).unwrap();
    assert_eq!(
        loaded.rts.objects.fields,
        vec![second, first],
        "the list comes back in its order"
    );
    assert_eq!(
        loaded.rts.marked.iter().copied().collect::<Vec<_>>(),
        vec![cells[1]],
        "the work mark is rebuilt from the cell array after init_rts"
    );
    assert_ne!(
        loaded.grid.flags(cells[1]) & sf_game::map::cell_flags::WORK,
        0
    );
    for (id, cell) in [(first, cells[0]), (second, cells[1])] {
        let field = loaded
            .rts
            .objects
            .resources
            .get(&id)
            .unwrap_or_else(|| panic!("the field {id} is in the table"));
        assert_eq!((field.kind, field.cell, field.size), (0x300, cell, 1));
        assert!(loaded.map_objects.object(id).is_some(), "its object row");
    }
    // The reloaded world writes the same file (the field list was not rewritten).
    let again = session.save(&loaded).unwrap();
    assert_eq!(again, bytes, "the reloaded world resaves byte-identically");
}

/// PATH-01-14: the coarse node graph updated in place comes back from a save file, through the
/// app's RTS apply, and from a map's dump, with its own node numbers, list orders and freed
/// nodes - although the image stores only their differences from a build of the saved cells.
#[test]
fn the_node_graph_comes_back_from_a_save_and_a_map_dump() {
    use sf_game::map::cell_flags as cf;
    let Some((env, doc)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let (mut world, hero) = fresh_world(&env, &doc);
    let rts = std::sync::Arc::new(sf_game::rts::RtsCatalog::from_database(&env.database));
    let footprints = std::sync::Arc::new(env.catalog.clone());
    world.init_rts(&doc, Some(rts.clone()), Some(footprints.clone()));
    // Twelve blocks of a building's size on open ground, then four torn down.
    let mut placed = Vec::new();
    for k in 0..4000u32 {
        if placed.len() == 12 {
            break;
        }
        let lo = Cell::new(40 + (k * 37 % 400) as u16, 60 + (k * 53 % 400) as u16);
        let cells: Vec<Cell> = (0..36)
            .map(|i| Cell::new(lo.x + i % 6, lo.y + i / 6))
            .collect();
        let open =
            |c: &Cell| world.grid.passable(*c) && !world.figures().any(|(_, f)| f.cell == *c);
        if !cells.iter().all(open) {
            continue;
        }
        let old: Vec<_> = cells
            .iter()
            .map(|&c| (c, world.grid.cell(c).copied().unwrap()))
            .collect();
        for &(c, state) in &old {
            world
                .grid
                .set_dynamic(c, state.flags | cf::BLOCKED, 0, state.path_bits);
        }
        world.tick += 700;
        world.blocking_changed(lo, Cell::new(lo.x + 5, lo.y + 5));
        placed.push((lo, old));
    }
    for (lo, old) in placed.iter().take(4) {
        for &(c, state) in old {
            world.grid.set_dynamic(c, state.flags, state.sector, 0);
        }
        world.tick += 10;
        world.blocking_changed(*lo, Cell::new(lo.x + 5, lo.y + 5));
    }
    assert!(!world.quads.free_nodes().is_empty(), "nodes were freed");
    assert_ne!(world.quads, sf_game::quad::QuadTree::build(&world.grid));

    let spec = spec(hero);
    let inputs = FreshInputs {
        world: &world,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let bytes = build_save(&inputs, &Overrides::default()).unwrap();
    let corpus = env.corpus.clone();
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = context(&env, &read_map);
    let (mut loaded, session) = sf_gamesave::load(&bytes, &ctx).unwrap();
    assert!(loaded.quads == world.quads, "after the load");
    loaded.init_rts(&doc, Some(rts.clone()), Some(footprints.clone()));
    session.apply_rts(&mut loaded).unwrap();
    assert!(loaded.quads == world.quads, "after the RTS chunks");

    let dump = sf_gamesave::platform::capture(sf_gamesave::platform::Capture {
        world: &world,
        doc: &doc,
        database: Some(&env.database),
        player: "Grarg",
        map_path: &spec.map_path,
        platform: 0,
        avatar: Some(hero),
        scripts: None,
        fog: None,
    })
    .unwrap();
    let (mut visited, _) = fresh_world(&env, &doc);
    visited.init_rts(&doc, Some(rts), Some(footprints));
    let problems = sf_gamesave::platform::apply(&mut visited, &dump).unwrap();
    assert!(problems.is_empty(), "{problems:?}");
    assert!(visited.quads == world.quads, "after the map's dump");
}
