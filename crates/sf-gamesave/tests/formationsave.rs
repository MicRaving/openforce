// SPDX-License-Identifier: GPL-3.0-or-later
//! A formation survives a save and a load (FORMATION-01-02, -06): the engine's chunk `0x0E`
//! (save 0x007106CD, load 0x0070FB25) carries the records, and a group that was ordered on walks
//! as one on its slots after the load instead of becoming a loose selection.
//!
//! Needs the install and the T-001 saves; the retail-chunk test also reads the owner's save folder
//! (`OPENFORCE_RETAIL_SAVES`, else `%USERPROFILE%\Documents\SpellForce\SAVE`). Each test skips
//! when its input is absent.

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
use sf_game::formation::{flag, kind};
use sf_game::rts::RtsCatalog;
use sf_game::{Cell, GridPlanner, JobTable, World};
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

/// The platform dump the save's outer `0x1C` names (the current map).
fn current_dump(bytes: &[u8]) -> Option<sf_save::Dump> {
    let file = sf_save::SaveFile::parse(bytes).ok()?;
    let chunk = file.chunk(0x1C, 0)?;
    let mut cursor = sf_io::bytes::Cursor::new(&chunk.payload);
    let name = sf_save::wstr::WStr::read(&mut cursor).ok()?.text();
    file.dump(&name).ok()
}

fn formation_chunk(bytes: &[u8]) -> Option<sf_save::SaveChunk> {
    current_dump(bytes)?
        .chunk(sf_gamesave::CHUNK_FORMATIONS, 0)
        .cloned()
}

/// A retail save whose current map's dump carries a formation chunk. The chunk exists only when
/// the world held a formation at save time (six of the owner's hundred saves).
fn retail_save_with_formations() -> Option<(String, Vec<u8>)> {
    let dir = std::env::var_os("OPENFORCE_RETAIL_SAVES")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|h| PathBuf::from(h).join("Documents/SpellForce/SAVE"))
        })?;
    let mut stack = vec![dir];
    let mut files = Vec::new();
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("sav")) {
                files.push(p);
            }
        }
    }
    files.sort();
    for p in files {
        let Ok(bytes) = std::fs::read(&p) else {
            continue;
        };
        if formation_chunk(&bytes).is_some() {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            return Some((name, bytes));
        }
    }
    None
}

/// A cell `from` `steps` cells away, on the map, open, and in the same walk sector as `from`: the
/// click a group can be sent to without leaving its region.
fn open_cell_near(world: &World, from: Cell, steps: u16) -> Option<Cell> {
    use sf_game::map::cell_flags;
    let sector = world.grid.sector(from);
    let mut offsets = Vec::new();
    for r in steps..=steps + 4 {
        for (dx, dy) in [
            (r, 0),
            (0, r),
            (0u16.wrapping_sub(r), 0),
            (0, 0u16.wrapping_sub(r)),
            (r, r),
        ] {
            offsets.push((dx, dy));
        }
    }
    offsets.into_iter().find_map(|(dx, dy)| {
        let cell = Cell::new(from.x.wrapping_add(dx), from.y.wrapping_add(dy));
        let data = world.grid.cell(cell)?;
        (data.path_bits != 0
            && data.flags & cell_flags::BLOCKED == 0
            && world.grid.sector(cell) == sector)
            .then_some(cell)
    })
}

fn run(world: &mut World, ticks: u32) {
    let mut planner = GridPlanner;
    for _ in 0..ticks {
        world.step(&mut planner);
    }
}

/// The three-player-figure group of the T-001 save, excluding the avatar (which never joins).
fn joinable(world: &World, count: usize) -> Vec<u16> {
    let avatar = world.avatar();
    world
        .figures()
        .filter(|(i, f)| f.owner == 1 && !f.is_free() && Some(*i) != avatar && f.job.task != 12)
        .map(|(i, _)| i)
        .take(count)
        .collect()
}

/// A cell whose 5 x 5 block lies on the map, is open in all eight directions and holds no figure:
/// a patch where a formation can be laid out and walked without a closed edge in the way. The
/// search walks the engine's spiral out from `centre` (the avatar at a campaign start).
fn clear_patch(world: &World, centre: Cell) -> Option<Cell> {
    use sf_game::map::cell_flags;
    let open = |cell: Cell| {
        world
            .grid
            .cell(cell)
            .is_some_and(|c| c.path_bits == 0xFF && c.flags & cell_flags::BLOCKED == 0)
            && world.figures().all(|(_, f)| f.cell != cell)
    };
    for (dx, dy) in sf_game::spells::spiral().iter().copied().take(4000) {
        let base = Cell::new(
            centre.x.wrapping_add(dx as u16),
            centre.y.wrapping_add(dy as u16),
        );
        let all = (0..5u16).all(|oy| {
            (0..5u16).all(|ox| open(Cell::new(base.x.wrapping_add(ox), base.y.wrapping_add(oy))))
        });
        if all {
            return Some(Cell::new(base.x + 2, base.y + 2));
        }
    }
    None
}

/// Put the group on a clear patch, out of its old jobs and followers, so the test measures the
/// formation and not a wall or a master the save happened to place across the slots.
fn place_group(world: &mut World, ids: &[u16]) -> Option<Cell> {
    let centre = world
        .avatar()
        .and_then(|a| world.figure(a))
        .map(|f| f.cell)?;
    let base = clear_patch(world, centre)?;
    for (k, fig) in ids.iter().enumerate() {
        let cell = Cell::new(base.x + (k as u16 % 2), base.y + (k as u16 / 2));
        let f = world.figure_mut(*fig)?;
        f.cell = cell;
        f.destination = cell;
        f.job = sf_game::JobRecord {
            id: sf_game::JobId::WARRIOR_NOTHING,
            task: 11,
            ..sf_game::JobRecord::default()
        };
        f.next_job = sf_game::JobRecord::default();
        f.previous_job = sf_game::JobRecord::default();
        f.order_queue.clear();
        f.manual = None;
        f.continuing_goto = None;
        f.master = 0;
        f.flags &= !sf_game::figure::figure_flags::FOLLOW;
        f.formation = 0;
        f.formation_walk_modifier = 0;
        f.path_code = sf_game::PathCode::default();
        f.path_direction = sf_game::Direction::default();
        f.path_wish = 0;
        f.path_wait = 0;
        f.countdown = 0;
    }
    Some(base)
}

#[test]
fn a_group_ordered_on_walks_as_one_on_its_slots_after_a_save_and_a_load() {
    let (Some(env), Some(main)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 saves absent");
        return;
    };
    // The retail source holds no formation, so the save must gain the engine's chunk.
    assert!(
        formation_chunk(&main).is_none(),
        "the T-001 save holds no formation chunk"
    );
    let (mut world, session) = env.load(&main);
    let ids = joinable(&world, 3);
    assert_eq!(ids.len(), 3);
    assert!(
        place_group(&mut world, &ids).is_some(),
        "a clear patch for the group"
    );
    assert!(world.toggle_formation(&ids, kind::TWO_ROWS));
    run(&mut world, 30);
    let id = world.group_formation(&ids).expect("one formation");
    let leader = world.formation_leader(id).expect("a leader");
    let target = open_cell_near(&world, leader, 6).expect("an open cell six away");
    // The group is a formation: the click walks it as one, no member gets an order of its own.
    assert!(world.order_group_walk(&ids, target, true).is_empty());
    let before = world.formation(id).unwrap().clone();
    // Six cells away at the minimum pace (4 ticks a step, no member walking yet) arrives inside
    // 30 ticks: eight ticks is one or two steps into the walk.
    run(&mut world, 8);
    let walking = world.formation(id).unwrap().clone();
    assert!(!walking.arrived(), "saved mid-walk");
    assert!(
        !walking.path.is_empty() || !before.path.is_empty(),
        "the leader keeps a stored route"
    );

    let written = session.save(&world).expect("the save");
    assert_ne!(written, main, "the formation reached the file");
    let chunk = formation_chunk(&written).expect("chunk 0x0E was appended");
    assert_eq!(chunk.version, sf_gamesave::FORMATION_CHUNK_VERSION);
    let table = sf_game::savegame::FormationTable::decode(&chunk.payload, chunk.version)
        .expect("the formation chunk reads");
    // The AI's own groups may form formations of their own during the ticks above; this test's
    // group is the one it ordered on.
    let saved = table
        .formations
        .iter()
        .find(|f| f.id == id)
        .expect("the formation is in the chunk");
    assert_eq!(saved.id, id);
    assert_eq!(saved.kind, kind::TWO_ROWS);
    assert!(saved.has_flag(flag::ACTIVE));
    assert_eq!(saved.members, walking.members);
    assert_eq!(saved.history, walking.history, "the ten step history");
    assert_eq!(saved.route, walking.route);
    assert_eq!(saved.field_2a, walking.field_2a);
    assert_eq!(
        (saved.leader, saved.target),
        (walking.leader, walking.target)
    );
    assert_eq!(
        (saved.last_step, saved.heading, saved.mode, saved.flags),
        (
            walking.last_step,
            walking.heading,
            walking.mode,
            walking.flags
        )
    );

    // The load: the same formation, the group is one, and every member names it.
    let (mut back, session2) = env.load(&written);
    assert_eq!(back.group_formation(&ids), Some(id), "still one formation");
    let restored = back.formation(id).expect("the formation is back").clone();
    assert_eq!(restored, walking);
    for fig in &ids {
        assert_eq!(back.figure(*fig).unwrap().formation, id, "figure {fig}");
    }
    // The walk continues on the stored route; the members settle on their slots.
    let mut ticks = 0;
    while !back.formation(id).unwrap().arrived() && ticks < 1200 {
        run(&mut back, 1);
        ticks += 1;
    }
    assert!(back.formation(id).unwrap().arrived(), "the leader arrived");
    run(&mut back, 300);
    let f = back.formation(id).unwrap();
    for fig in &ids {
        assert_eq!(
            back.figure(*fig).unwrap().cell,
            f.slot_cell(*fig).expect("a member slot"),
            "member {fig} stands on its slot"
        );
    }
    // A fresh order on the loaded group is a formation walk again, not a loose selection.
    let leader = back.formation_leader(id).expect("a leader");
    let next = open_cell_near(&back, leader, 4).expect("an open cell four away");
    assert!(
        back.order_group_walk(&ids, next, true).is_empty(),
        "no member gets an order of its own"
    );
    assert_eq!(back.formation(id).unwrap().target, (next.x, next.y));
    // A save of the loaded world keeps the chunk and writes the state it holds.
    let again = session2.save(&back).expect("the resave");
    let chunk2 = formation_chunk(&again).expect("the chunk stays");
    let table2 = sf_game::savegame::FormationTable::decode(&chunk2.payload, chunk2.version)
        .expect("the rewritten chunk reads");
    assert_eq!(
        table2.formations.iter().find(|f| f.id == id),
        back.formation(id),
        "the saved table is the world's"
    );
}

/// FORMATION-01-06 / SIM-15: a formation saved mid-march keeps the leader's quad route in its
/// chunk `0x0E` and the trigger follows it after the load (0x00721B30, 0x007218E0) - the saved
/// route is consumed as the leader advances, and the march takes the same cells, tick for tick,
/// as the run that was never saved.
#[test]
fn a_formation_saved_mid_march_continues_on_the_saved_quad_route() {
    let (Some(env), Some(main)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 saves absent");
        return;
    };
    let (mut world, session) = env.load(&main);
    let ids = joinable(&world, 3);
    assert_eq!(ids.len(), 3);
    assert!(
        place_group(&mut world, &ids).is_some(),
        "a clear patch for the group"
    );
    assert!(world.toggle_formation(&ids, kind::TWO_ROWS));
    run(&mut world, 30);
    let id = world.group_formation(&ids).expect("one formation");
    let leader = world.formation_leader(id).expect("a leader");
    // A click far past the 19-cell direct radius, so the leader takes a quad route; the cell
    // lies in its own walk sector, as the node A* needs.
    let target = open_cell_near(&world, leader, 22).expect("an open cell 22 away");
    assert!(
        world.order_group_walk(&ids, target, true).is_empty(),
        "the formation walks as one"
    );
    // March until the route is there and a few steps have been taken on it.
    let mut ticks = 0;
    while ticks < 400 && world.formation(id).is_some_and(|f| f.route.is_empty()) {
        run(&mut world, 1);
        ticks += 1;
    }
    let routed = world.formation(id).expect("the formation").clone();
    assert!(!routed.arrived(), "mid-march");
    assert!(
        routed.route.len() >= 4,
        "a quad route of {} nodes",
        routed.route.len()
    );
    assert!(routed.has_flag(flag::ROUTE), "the route's flag");
    run(&mut world, 8);
    let walking = world.formation(id).expect("the formation").clone();
    assert!(!walking.arrived(), "still mid-march");
    let route_at_save = walking.route.clone();

    let written = session.save(&world).expect("the save");
    let chunk = formation_chunk(&written).expect("chunk 0x0E was appended");
    let table = sf_game::savegame::FormationTable::decode(&chunk.payload, chunk.version)
        .expect("the formation chunk reads");
    let saved = table
        .formations
        .iter()
        .find(|f| f.id == id)
        .expect("the formation is in the chunk");
    assert_eq!(saved.route, route_at_save, "the route is in the chunk");
    assert!(saved.has_flag(flag::ROUTE));

    // The load brings it back, and the loaded march matches the run that was not saved.
    let (mut back, _session2) = env.load(&written);
    let restored = back.formation(id).expect("the formation is back").clone();
    assert_eq!(restored.route, route_at_save, "the route comes back");
    assert!(restored.has_flag(flag::ROUTE));
    let mut shortened = false;
    let mut compared = 0;
    for _ in 0..80 {
        run(&mut world, 1);
        run(&mut back, 1);
        let (a, b) = (
            world.formation(id).expect("the run's formation").clone(),
            back.formation(id).expect("the loaded formation").clone(),
        );
        assert_eq!(a.leader, b.leader, "tick {}: the leader", world.tick);
        assert_eq!(a.route, b.route, "tick {}: the route", world.tick);
        assert_eq!(a.path, b.path, "tick {}: the plan", world.tick);
        assert_eq!(a.heading, b.heading, "tick {}: the heading", world.tick);
        for fig in &ids {
            assert_eq!(
                world.figure(*fig).map(|f| f.cell),
                back.figure(*fig).map(|f| f.cell),
                "tick {}: figure {fig}",
                world.tick
            );
        }
        shortened |= b.route.len() < route_at_save.len();
        compared += 1;
        if b.arrived() {
            break;
        }
    }
    assert!(compared >= 20, "the march lasted {compared} ticks");
    assert!(
        shortened,
        "the loaded leader consumed its saved route (still {} nodes)",
        back.formation(id).map_or(0, |f| f.route.len())
    );
}

#[test]
fn a_save_with_no_formation_writes_no_formation_chunk() {
    let (Some(env), Some(main)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 saves absent");
        return;
    };
    assert!(formation_chunk(&main).is_none());
    let (world, session) = env.load(&main);
    assert!(world.formations.is_empty());
    let written = session.save(&world).expect("the save");
    assert!(
        formation_chunk(&written).is_none(),
        "a world without a formation adds no chunk 0x0E"
    );
    assert_eq!(written, main, "the source save is written byte for byte");
}

/// FORMATION-01-02 / SAVE-01-10: a retail chunk 0x0E survives an untouched load and resave byte
/// for byte, including the unread `+0x2A` word and the quad route the ROUTE flag keeps.
#[test]
fn a_retail_formation_chunk_resaves_byte_for_byte() {
    let Some(env) = env() else {
        println!("skip: install or corpus absent");
        return;
    };
    let Some((name, bytes)) = retail_save_with_formations() else {
        println!("skip: no retail save with a formation chunk in the save folder");
        return;
    };
    let before = formation_chunk(&bytes).expect("the source chunk");
    let table = sf_game::savegame::FormationTable::decode(&before.payload, before.version)
        .expect("the retail chunk reads");
    assert!(!table.is_empty());
    let (world, session) = env.load(&bytes);
    let written = session.save(&world).expect("the resave");
    let after = formation_chunk(&written).expect("the chunk survives");
    assert_eq!(after.version, before.version, "{name}: the chunk version");
    assert_eq!(
        after.payload, before.payload,
        "{name}: chunk 0x0E changed on an unchanged resave"
    );
    assert_eq!(
        written, bytes,
        "{name}: an untouched resave of a save with a formation is its source"
    );
    assert_eq!(
        sf_game::savegame::FormationTable::decode(&after.payload, after.version).unwrap(),
        table
    );
}
