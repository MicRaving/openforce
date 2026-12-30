// SPDX-License-Identifier: GPL-3.0-or-later
//! The RTS state of the T-001 saves (RTS-01-14): the buildings, goods, rune power and the
//! claimed monument are read into the world, an unchanged world writes the same file, and a
//! changed one writes its goods and buildings so that they load back.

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
    install: PathBuf,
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
        install,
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
fn the_rts_state_of_the_t001_saves_loads_and_saves_back() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    let s = world.rts.stocks.get(1);
    assert_eq!(
        [
            s.amount(0, good::WOOD),
            s.amount(0, good::STONE),
            s.amount(0, good::FOOD),
            s.amount(0, good::IRON)
        ],
        [30, 300, 200, 420],
        "the goods at step 11484"
    );
    assert_eq!(world.rts.power_of(1), (6300, 10_000));
    let own: Vec<u16> = world
        .rts
        .records
        .iter()
        .filter(|(_, r)| r.owner == 1)
        .map(|(i, _)| *i)
        .collect();
    assert_eq!(own, (11..=21).collect::<Vec<_>>());
    let forge = &world.rts.records[&21];
    assert_eq!(
        (forge.kind, forge.build_up, forge.build_max),
        (75, 140, 140)
    );
    assert!(!forge.is_complete());
    assert_eq!(
        world.rts.monuments[&1718].owner, 1,
        "the human monument is claimed"
    );
    assert_eq!(world.rts.monuments[&1718].exit, Some(Cell::new(188, 287)));

    // Unchanged: the same file.
    let written = session.save(&world).unwrap();
    assert!(
        written == bytes,
        "an unchanged world writes the source save"
    );

    // Changed: more wood, the forge finished; both load back.
    world.rts.stocks.get_mut(1).add(0, good::WOOD, 70);
    world.complete_building(21);
    let written = session.save(&world).unwrap();
    let (back, _) = env.load(&written);
    assert_eq!(back.rts.stocks.get(1).amount(0, good::WOOD), 100);
    assert!(back.rts.records[&21].is_complete());
}

/// The production queue (`0x21`), the slot's production time, the production-worker counters
/// and the army level go into a save and come back (RTS-01-14).
#[test]
fn the_production_queue_and_the_army_level_save_and_load_back() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    // The queue chunk of the T-001 save is empty (nothing queued at step 11484), and the
    // player has its 30 workers: the human headquarters (type 2) is raised to the medium one
    // (type 1: 40 workers, 0x00727880).
    let hq = world
        .rts
        .records
        .iter()
        .find(|(_, r)| r.owner == 1 && r.kind == 2)
        .map(|(i, _)| *i)
        .unwrap();
    world.rts.records.get_mut(&hq).unwrap().kind = 1;
    for _ in 0..3 {
        world
            .queue_production(1, 1718, sf_game::rts::ProductionItem::Worker)
            .unwrap();
    }
    world.monument_pass();
    let queued: Vec<u16> = world.rts.monuments[&1718]
        .queue
        .iter()
        .map(|p| p.figure)
        .collect();
    let (progress, duration) = (
        world.rts.monuments[&1718].progress,
        world.rts.monuments[&1718].duration,
    );
    assert_eq!(queued.len(), 3);
    assert!(progress > 0 && duration >= progress);
    world.rts.production_workers.insert((1, 1, 0), 2);
    world.rts.stocks.get_mut(1).add(0, good::FOOD, 100);
    assert!(world.buy_army_level(1, 0, 2));
    let written = session.save(&world).unwrap();
    let (back, _) = env.load(&written);
    let m = &back.rts.monuments[&1718];
    assert_eq!(
        m.queue.iter().map(|p| p.figure).collect::<Vec<_>>(),
        queued,
        "the queue comes back in order"
    );
    assert!(m
        .queue
        .iter()
        .all(|p| p.item == sf_game::rts::ProductionItem::Worker && p.creo == 137));
    assert_eq!((m.progress, m.duration), (progress, duration));
    assert_eq!(back.producers(1, 1, 0), 2);
    assert_eq!(back.army_level_of(1, 0), 2);
    assert_eq!(back.rts.stocks.get(1).amount(0, good::FOOD), 100);
    // The waiting figures come back waiting inside.
    for f in &queued {
        assert!(back
            .figure(*f)
            .is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::RESERVED_ONLY)));
    }
    // And saving the loaded world again writes the same file.
    let (again, session2) = env.load(&written);
    assert!(session2.save(&again).unwrap() == written);
}

/// RACE-014: a building's construction life fraction (x-data `0x0B`) goes into a save and comes
/// back, so a stroke does not restart short after a load (RTS-01-49).
#[test]
fn a_buildings_construction_life_fraction_saves_and_loads_back() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    assert_eq!(
        world.rts.records[&21].life_carry, 0,
        "the retail packet holds no fraction"
    );
    if let Some(r) = world.rts.records.get_mut(&21) {
        r.life_carry = 40_000;
    }
    // A building under construction with no worker in the world (the builders died, or the
    // world holds none): the building's packet does not depend on the worker table.
    world.rts.workers.clear();
    let written = session.save(&world).unwrap();
    assert!(written != bytes, "the fraction changed the x-data");
    let (back, session2) = env.load(&written);
    assert_eq!(back.rts.records[&21].life_carry, 40_000);
    assert!(
        session2.save(&back).unwrap() == written,
        "written again unchanged"
    );
}

/// The field list (`0x29`) and a building's loads, feeds and work flag (x-data `0x28`, 5,
/// `0x0E`) go into a save and come back (RTS-01-14, -23..-30).
#[test]
fn the_field_list_and_a_buildings_work_data_save_and_load_back() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    // The forge (building 21) is unfinished and its packet (x-key 1128) holds no keys yet.
    assert_eq!(world.rts.records[&21].kind, 75);
    assert_eq!(world.rts.objects.fields, Vec::<u16>::new());
    world.rts.objects.fields = vec![9000, 9001, 9002];
    let d = world.rts.building_data.entry(21).or_default();
    d.loads = 3;
    d.fed = 2;
    d.has_work = true;
    let written = session.save(&world).unwrap();
    assert!(written != bytes, "the field list and the x-data changed");
    let (back, session2) = env.load(&written);
    assert_eq!(back.rts.objects.fields, vec![9000, 9001, 9002]);
    let d = back.building_data(21);
    assert_eq!((d.loads, d.fed, d.has_work), (3, 2, true));
    // The reloaded world writes the same file again.
    assert!(session2.save(&back).unwrap() == written);
    // Clearing the list writes the empty chunk the retail save has, and the reload sees none.
    let (mut cleared, session3) = env.load(&written);
    cleared.rts.objects.fields.clear();
    let written2 = session3.save(&cleared).unwrap();
    let (empty, _) = env.load(&written2);
    assert!(empty.rts.objects.fields.is_empty());
}

/// A worker in the middle of a wood chain keeps its object, work and phase across a reload and
/// finishes the cut afterwards (RTS-01-14).
#[test]
fn a_worker_mid_chain_resumes_after_a_load() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    // A worker of the forest (kind 3) with a tree near the monument.
    let worker = world
        .figures()
        .find(|(i, f)| {
            f.owner == 1
                && world.is_worker(*i)
                && f.job.task == 3
                && !f.has_flag(sf_game::figure::figure_flags::DEAD)
        })
        .map(|(i, _)| i)
        .expect("a woodcutter");
    let tree = world
        .rts
        .objects
        .resources
        .iter()
        .filter(|(_, o)| o.kind & 0xFF00 == 0x0200 && o.amount >= 10)
        .map(|(id, o)| {
            (
                sf_game::buildings::engine_distance(o.cell, Cell::new(194, 293)),
                *id,
            )
        })
        .min()
        .map(|(_, id)| id)
        .expect("a tree");
    assert!(world.order_gather(worker, tree), "the order takes");
    // Run until the cut has strokes in hand.
    let mut guard = 0;
    while world.figure(worker).map_or(0, |f| f.job.id.0) != 26
        || world.rts.workers.get(&worker).map_or(0, |d| d.work) == 0
    {
        world.step(&mut sf_game::GridPlanner);
        guard += 1;
        assert!(guard < 6000, "the worker reaches its cut");
    }
    let before = world.rts.workers[&worker];
    assert!(before.work > 0 && before.target == tree);
    let written = session.save(&world).unwrap();
    let (mut back, session2) = env.load(&written);
    assert_eq!(back.rts.workers[&worker], before, "the x-data comes back");
    assert_eq!(back.figure(worker).unwrap().job.id.0, 26);
    let stock = back.rts.stocks.get(1).amount(0, good::WOOD);
    let mut guard = 0;
    while back.figure(worker).map_or(0, |f| f.job.id.0) != 27
        || back.figure(worker).map_or(0, |f| f.good) == 0
    {
        back.step(&mut sf_game::GridPlanner);
        guard += 1;
        assert!(guard < 3000, "the cut finishes after the load");
    }
    assert!(back.figure(worker).unwrap().good == 3, "a log is carried");
    while back.figure(worker).map_or(1, |f| f.job.id.0) != 23
        && back.figure(worker).map_or(1, |f| f.job.id.0) != 24
    {
        back.step(&mut sf_game::GridPlanner);
        guard += 1;
        assert!(guard < 6000, "the log is delivered");
        if back.rts.stocks.get(1).amount(0, good::WOOD) > stock {
            break;
        }
    }
    assert!(
        back.rts.stocks.get(1).amount(0, good::WOOD) > stock,
        "the reloaded worker delivers its log"
    );
    assert!(session2.save(&back).unwrap() != written, "the world moved");
}

/// SIM-24 / SAVE-01-T21 (0x006F7BB2, chunk `0x18` v3): a worker the world **built after a load**
/// has no record in the source save. The save gives it a packet of the pool and its chain data -
/// the object in x-data `0x1A`, the work and the phase - and the next load reads them back.
#[test]
fn a_worker_built_after_a_load_keeps_its_xdata() {
    use sf_game::figure::Figure;
    use sf_game::rts::task;
    use sf_game::rts::workers::WorkerData;

    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    let (tree, tree_cell) = world
        .rts
        .objects
        .resources
        .iter()
        .filter(|(_, o)| o.kind & 0xFF00 == 0x0200 && o.amount >= 10)
        .map(|(id, o)| (*id, o.cell))
        .next()
        .expect("a tree");
    // The figure a monument produced after the load: a slot the source save never held.
    let slot = world
        .figures()
        .map(|(i, _)| i)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    let mut worker = Figure {
        owner: 1,
        cell: tree_cell,
        race: 1,
        ..Figure::default()
    };
    worker.job.task = task::WOODCUTTER;
    world.insert(slot, worker);
    let data = WorkerData {
        area: tree_cell,
        target: tree,
        work: 37,
        phase: 1,
        ring: 4,
        plants: 0,
        deliver_to: 0,
        ..WorkerData::default()
    };
    world.rts.workers.insert(slot, data);

    let written = session.save(&world).unwrap();
    let (back, _) = env.load(&written);

    assert_eq!(
        back.rts.workers.get(&slot),
        Some(&data),
        "the packet the save added for the new figure comes back whole"
    );
}

/// A production queue in progress continues after a reload and ends where a straight run does
/// (RTS-01-05, -14).
#[test]
fn a_production_queue_mid_run_continues_after_a_reload() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut straight, session) = env.load(&bytes);
    // The hunters' prey map is not carried in a save (RTS-01-14, open): a hunter reloaded in
    // the middle of a hunt forgets its corpse. This test is about the queue, so the hunters are
    // put to rest in both runs (their state is compared elsewhere).
    quiet_hunters(&mut straight);
    let hq = straight
        .rts
        .records
        .iter()
        .find(|(_, r)| r.owner == 1 && r.kind == 2)
        .map(|(i, _)| *i)
        .unwrap();
    straight.rts.records.get_mut(&hq).unwrap().kind = 1;
    for _ in 0..3 {
        straight
            .queue_production(1, 1718, sf_game::rts::ProductionItem::Worker)
            .unwrap();
    }
    straight.monument_pass();
    for _ in 0..40 {
        straight.step(&mut sf_game::GridPlanner);
    }
    let mid = straight.state_hash();
    let rts_mid = rts_signature(&straight);
    let written = session.save(&straight).unwrap();
    let (mut back, _session2) = env.load(&written);
    back.rts.hunts.clear();
    assert_eq!(back.state_hash(), mid, "the same sim state at the save");
    assert_eq!(rts_signature(&back), rts_mid, "the same RTS state");
    assert_eq!(back.rng, straight.rng, "the same RNG words");
    assert!(
        sf_game::savegame::same_state(&straight, &back),
        "the same figures"
    );
    for i in 0..200 {
        straight.step(&mut sf_game::GridPlanner);
        back.step(&mut sf_game::GridPlanner);
        if back.state_hash() != straight.state_hash() {
            println!(
                "diverged at step {i}: tick {} vs {}",
                straight.tick, back.tick
            );
            for (idx, a) in straight.figures() {
                let b = back.figure(idx);
                if b != Some(a) {
                    println!("  figure {idx}: {a:?} vs {b:?}");
                }
            }
            break;
        }
    }
    assert_eq!(back.tick, straight.tick);
    assert_eq!(back.state_hash(), straight.state_hash());
    assert_eq!(rts_signature(&back), rts_signature(&straight));
    // The queue has produced the figures and the run is the straight run's (the files differ
    // only in the objects each session's source save already had, RTS-01-14's draft).
    let m = &back.rts.monuments[&1718];
    assert!(m.queue.is_empty(), "the queue emptied");
    assert_eq!(m.progress, 0);
}

/// The RTS state a reload must reproduce: the goods, the monuments' queues and times, the
/// buildings' work data and the building records (the workers' map may hold bookkeeping entries
/// for idle figures that no chain uses; `a_worker_mid_chain_resumes_after_a_load` checks those).
/// Puts every hunter to rest, so the hunters' unsaved prey map (RTS-01-14, open) does not
/// disturb a test about the production queue.
fn quiet_hunters(w: &mut World) {
    let hunters: Vec<u16> = w
        .figures()
        .filter(|(_, f)| matches!(f.job.task, 13 | 14))
        .map(|(i, _)| i)
        .collect();
    for i in hunters {
        if let Some(f) = w.figure_mut(i) {
            f.job.id = sf_game::JobId(1);
            f.job.target = sf_game::JobTarget::default();
            f.countdown = 5;
            f.anim_length = 5;
        }
    }
    w.rts.hunts.clear();
    w.rts.meat.clear();
}

/// The RTS state a reload must reproduce: the goods, the monuments' queues and times, the
#[allow(clippy::type_complexity)]
fn rts_signature(
    w: &World,
) -> (
    Vec<(u16, [u32; 20], [u32; 20])>,
    Vec<(u16, u16, u16, u16, u16, Vec<(u16, u16, u8, u16)>)>,
    Vec<(u16, u16, u16, bool)>,
    Vec<(u16, sf_game::rts::BuildingRecord)>,
) {
    let stocks = w
        .rts
        .stocks
        .players
        .iter()
        .map(|(p, s)| (*p, s.amounts[0], s.amounts[1]))
        .collect();
    let monuments = w
        .rts
        .monuments
        .iter()
        .map(|(id, m)| {
            (
                *id,
                m.owner,
                m.progress,
                m.duration,
                m.timer,
                m.queue
                    .iter()
                    .map(|p| {
                        (
                            p.figure,
                            p.creo,
                            p.tag,
                            u16::from(p.item == sf_game::rts::ProductionItem::Worker),
                        )
                    })
                    .collect(),
            )
        })
        .collect();
    let buildings = w
        .rts
        .building_data
        .iter()
        .map(|(i, d)| (*i, d.loads, d.fed, d.has_work))
        .collect();
    let records = w.rts.records.iter().map(|(i, r)| (*i, r.clone())).collect();
    (stocks, monuments, buildings, records)
}

/// A running building upgrade and the player's upgrade list go into a save and come back; the
/// reloaded world finishes the countdown and learns the upgrade (RTS-01-37, SAVE-01-13).
#[test]
fn a_running_upgrade_and_the_upgrade_list_save_and_load_back() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    // The headquarters becomes the large one (type 3), where the titan (upgrade 1) is bought.
    let hq = world
        .rts
        .records
        .iter()
        .find(|(_, r)| r.owner == 1 && r.kind == 2)
        .map(|(i, _)| *i)
        .unwrap();
    world.rts.records.get_mut(&hq).unwrap().kind = 3;
    let cost = world.rts.catalog.as_ref().unwrap().upgrades[&1]
        .cost
        .clone();
    for (g, n) in &cost {
        world.rts.stocks.get_mut(1).add(0, *g, u32::from(*n));
    }
    world.activate_upgrade(1, hq, 1).unwrap();
    world.has_upgrade(1, 1); // pending, not learned
    for _ in 0..30 {
        world.step(&mut sf_game::GridPlanner);
    }
    let running = world.rts.upgrading.clone();
    assert_eq!(running.len(), 1);
    let written = session.save(&world).unwrap();
    let (mut back, session2) = env.load(&written);
    assert_eq!(back.rts.upgrading, running, "the countdown comes back");
    assert!(back.holds_upgrade(1, 1) && !back.has_upgrade(1, 1));
    assert_eq!(
        session2.save(&back).unwrap(),
        written,
        "saving the loaded world again writes the same file"
    );
    // The countdown runs out in the reloaded world.
    for _ in 0..1300 {
        back.step(&mut sf_game::GridPlanner);
    }
    assert!(back.has_upgrade(1, 1), "learned when the countdown ends");
    assert!(back.rts.upgrading.is_empty());
}

/// A rally point (RTS-01-42, command 0xFD4) is the slot's exit cell, and that exit cell is part of
/// the slot record (`0x33`, SAVE-01-T5; writer 0x00755570): a set rally point survives a save and
/// reload, and the produced worker walks to the saved cell instead of the angle's default exit.
#[test]
fn a_rally_point_survives_a_save_and_reload() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    // The human monument is claimed and its exit is the claim's default cell (6 cells out on the
    // side it faces away from; RTS-01-04).
    assert_eq!(world.rts.monuments[&1718].owner, 1);
    let default_exit = Cell::new(188, 287);
    assert_eq!(world.rts.monuments[&1718].exit, Some(default_exit));
    assert_eq!(
        world.monument_default_exit(1718),
        Some(default_exit),
        "the claim's default exit is no rally point (the flag shows only for a set one)"
    );
    // A rally point three steps off the default exit, in the monument's own walk sector (the
    // tool's test 0x006B99A0). (187, 286) is a hole in this save's grid (a building stands on it at
    // step 11484), so the fresh scenario can use it and this world cannot.
    let rally = Cell::new(185, 284);
    assert!(
        world.rally_allowed(1, 1718, rally),
        "the rally cell is in the sector"
    );
    world.set_rally_point(1, 1718, rally).unwrap();
    assert_eq!(world.rts.monuments[&1718].exit, Some(rally));
    assert_ne!(
        world.monument_default_exit(1718),
        Some(rally),
        "a set rally point differs from the angle's default, so the flag shows"
    );

    // A produced army unit walks to the rally cell (workers always walk to the monument's front,
    // 0x006BEC60): the released walk's target is the standing place around the slot's exit
    // (0x006BEC60 -> 0x0074EAE0).
    let (figure, before) = released_army_target(&mut world, 1718);
    let expected = world
        .standing_place(figure, rally, 15, true)
        .unwrap_or(rally);
    assert_eq!(
        before, expected,
        "the worker walks to the rally cell's standing place, not the default exit's"
    );

    // The exit cell changed, so the save differs, and the reload keeps the rally point.
    let written = session.save(&world).unwrap();
    assert!(written != bytes, "the exit cell changed the slot chunk");
    let (mut back, session2) = env.load(&written);
    assert_eq!(
        back.rts.monuments[&1718].exit,
        Some(rally),
        "the set rally point comes back"
    );
    assert_ne!(
        back.monument_default_exit(1718),
        Some(rally),
        "and still differs from the default, so the flag shows again"
    );
    assert!(
        session2.save(&back).unwrap() == written,
        "and the reloaded world writes the same file again"
    );
    // The reloaded world's produced army unit still walks to the saved cell.
    let (figure, after) = released_army_target(&mut back, 1718);
    let expected = back
        .standing_place(figure, rally, 15, true)
        .unwrap_or(rally);
    assert_eq!(
        after, expected,
        "the reloaded world walks to the saved cell"
    );
}

/// Queue one army unit (Human Recruit, 543) at the monument, run the production out at once and
/// return the released figure and its walk target (the slot's exit cell's standing place).
fn released_army_target(world: &mut World, monument: u16) -> (u16, Cell) {
    // The small headquarters caps the human workers at 30 and the T-001 save has them; the medium
    // one (kind 1) has room (0x00727880), as `the_production_queue_...` does. Idempotent, so the
    // reloaded world (already medium) is fine.
    let hq: Vec<u16> = world
        .rts
        .records
        .iter()
        .filter(|(_, r)| r.owner == 1 && matches!(r.kind, 1 | 2))
        .map(|(i, _)| *i)
        .collect();
    for i in &hq {
        world.rts.records.get_mut(i).unwrap().kind = 1;
    }
    assert!(!hq.is_empty(), "the player's headquarters");
    // Human recruit 543 costs 50 iron and needs the human forge's iron category (race 1, 0).
    world.rts.stocks.get_mut(1).add(0, good::IRON, 500);
    world.rts.production_workers.insert((1, 1, 0), 1);
    world
        .queue_production(1, monument, sf_game::rts::ProductionItem::Unit(543))
        .unwrap();
    world.monument_pass(); // starts the production
    let figure = world.rts.monuments[&monument].queue.front().unwrap().figure;
    world.rts.monuments.get_mut(&monument).unwrap().progress = 1;
    world.monument_pass(); // runs it out and releases the unit
    let f = world.figure(figure).unwrap();
    assert_eq!(f.job.id, sf_game::JobId::GOTO, "the released unit walks");
    (figure, Cell::new(f.job.walk_to.0, f.job.walk_to.1))
}

/// RTS-01-44: the slot chunk `0x33` carries each special's bound rune-board places (writer
/// 0x00755570: `u16 n, n x u8` after the exit cell) and the figure record its place (+506,
/// 0x006B6FB0). The retail T-001 save's places are printed and pinned; a world that binds,
/// saves and loads keeps the binding, and giving the monument up then kills the place's figures.
#[test]
fn bound_places_save_load_and_the_abandon_kills_after_a_load() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    let retail = world
        .rts
        .bound_places
        .get(&1718)
        .cloned()
        .unwrap_or_default();
    let placed: Vec<(u16, u8)> = world
        .figures()
        .filter(|(_, f)| !f.is_free() && f.owner == 1 && f.board_place != 0)
        .map(|(i, f)| (i, f.board_place))
        .collect();
    println!(
        "retail T-001: monument 1718 places {retail:?}; player 1 figures with a place: {}",
        placed.len()
    );
    println!(
        "first placed figures: {:?}",
        placed.iter().take(6).collect::<Vec<_>>()
    );

    // The retail engine wrote the human place (type 0 * 16 + 1) for the claimed human monument
    // and into each of the 30 workers it produced there.
    assert_eq!(retail, vec![1]);
    assert_eq!(placed.len(), 30);
    assert!(placed.iter().all(|(_, p)| *p == 1));
    let worker = placed[0].0;
    // Bind again (a no-op: the place is held), save, load.
    assert!(!world.bind_monument_place(1, 1718, 1));
    // A longer list (a second place) is spliced into the record and read back.
    world.rts.bound_places.insert(1718, vec![1, 0x11]);
    let written = session.save(&world).unwrap();
    let (mut back, _) = env.load(&written);
    assert_eq!(back.rts.bound_places.get(&1718), Some(&vec![1, 0x11]));
    assert_eq!(back.figure(worker).unwrap().board_place, 1);
    assert_eq!(back.places_holding(1, 1), 1, "the only human monument");
    assert!(back.release_monument(1, 1718));
    assert!(back
        .figure(worker)
        .unwrap()
        .has_flag(sf_game::figure::figure_flags::DEAD));
}

/// RTS-01-14/-23: a retail save's field list (chunk `0x29` v1, the Campaign3 autosave's Onyx
/// Shores dump: 55 `u16` ids in the object manager's order) loads into the world in the chunk's
/// order and is not rewritten - a save whose dump holds a non-empty retail field list resaves
/// byte for byte (0x0071DB20: the vector, no header, no count). The dry list is planted into the
/// T-001 start save's current dump, whose own list is empty.
#[test]
fn a_retail_field_list_loads_in_order_and_resaves_byte_identically() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell start.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let retail = env
        .install
        .join("save")
        .join("campaign3")
        .join("MicRaving~AUTOSAVE.sav");
    let Ok(retail) = std::fs::read(&retail) else {
        println!("skip: {retail:?} absent");
        return;
    };
    let retail_file = sf_save::SaveFile::parse(&retail).unwrap();
    let p203 = retail_file.dump("P203_Onyx_Shores.sav").unwrap();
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
    let planted = sf_save::SaveFile::parse(&bytes)
        .unwrap()
        .write_dump_chunk("000_Greyfell.sav", 0x29, 1, &chunk.payload)
        .unwrap();
    assert!(planted != bytes, "the chunk changed the file");
    let (world, session) = env.load(&planted);
    assert_eq!(
        world.rts.objects.fields, ids,
        "the chunk's ids come back in its order"
    );
    let again = session.save(&world).unwrap();
    assert_eq!(
        again, planted,
        "the retail field list resaves byte for byte"
    );
}

/// RTS-01-23/-14: a farmer walking to (or working) its sow cell and the cell's work mark (`0x100`)
/// are one state across a save - the mark is in the cell array, the worker's area (x-data 3/4) in
/// its packet, and after the load the sow happens on the marked cell and clears the mark. A small
/// headquarters (2) and a grain farm (12) are placed first, the economy tests' way (Greyfell has
/// neither).
#[test]
fn a_farmers_sow_mark_and_its_worker_survive_a_load_together() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    let place = |world: &mut World, kind: u8, near: Cell| -> u16 {
        world.rts.fast_build = true;
        let def = world.rts.catalog.as_ref().unwrap().buildings[&kind].clone();
        for (g, n) in &def.cost {
            world.rts.stocks.get_mut(1).add(
                sf_game::rts::goods::side_of_race(def.race),
                *g,
                u32::from(*n),
            );
        }
        for r in 0..30u16 {
            for dy in 0..=2 * r {
                for dx in 0..=2 * r {
                    let at = Cell::new(near.x + dx - r, near.y + dy - r);
                    if world.site_free(kind, at, 0) {
                        let b = world.place_building(1, kind, at, 0, &[]).unwrap();
                        world.complete_building(b);
                        return b;
                    }
                }
            }
        }
        panic!("no site for building {kind} near {near:?}");
    };
    place(&mut world, 2, Cell::new(206, 300));
    let farm = place(&mut world, 12, Cell::new(206, 280));
    let worker = world
        .figures()
        .find(|(i, f)| {
            f.owner == 1 && world.is_worker(*i) && !f.has_flag(sf_game::figure::figure_flags::DEAD)
        })
        .map(|(i, _)| i)
        .expect("the main save's workers");
    assert!(world.employ(worker, farm), "the worker becomes a farmer");
    // Wait until the farmer marked its sow cell and walks to it (84) or sows (85); the worker's
    // area is the marked cell.
    let mut guard = 0u32;
    let (cell, job) = loop {
        world.step(&mut sf_game::GridPlanner);
        guard += 1;
        let job = world.figure(worker).map_or(0, |f| f.job.id.0);
        let area = world.rts.workers.get(&worker).map(|d| d.area);
        if (job == 84 || job == 85) && area.is_some_and(|c| world.work_marks().any(|m| m == c)) {
            break (area.unwrap(), job);
        }
        assert!(
            guard < 900,
            "the farmer marks a sow cell and walks (job {job})"
        );
    };
    assert_eq!(
        world.grid.flags(cell) & sf_game::map::cell_flags::WORK,
        0x100
    );
    let written = session.save(&world).unwrap();
    let (mut back, session2) = env.load(&written);
    assert!(
        back.work_marks().any(|c| c == cell),
        "the mark comes back from the cell array"
    );
    assert_eq!(
        back.rts.workers.get(&worker).map(|d| d.area),
        Some(cell),
        "the worker's area is the marked cell"
    );
    assert_eq!(back.figure(worker).map(|f| f.job.id.0), Some(job));
    // The sow completes on that cell: the field is in the list and the mark is cleared.
    let mut guard = 0u32;
    while !back.rts.objects.fields.iter().any(|id| {
        back.rts
            .objects
            .resources
            .get(id)
            .is_some_and(|o| o.cell == cell)
    }) {
        back.step(&mut sf_game::GridPlanner);
        guard += 1;
        assert!(guard < 1200, "the sow completes after the load");
    }
    assert!(
        !back.work_marks().any(|c| c == cell),
        "the sow clears the mark"
    );
    assert_ne!(
        session2.save(&back).unwrap(),
        written,
        "the sown field changed the save"
    );
}

/// SAVE-01-T16, RACE-01-10, SAVE-01-T56: a building's entry claim - which figure holds which of
/// its entry cells - is part of the world (`RtsState::entry_claims`), and its occupant word is in
/// the record's own 7-byte entry vector: `World::set_entry_claim` writes it when the claim is
/// taken (0x006C84C0), so chunk `0x0A` carries it for the original, and the extras image carries
/// the map for our own load. A claimed entry is the reason a worker does not go through a door
/// another figure holds. The claim and the figure's job that makes it live are both state a save
/// keeps.
#[test]
fn an_entry_claim_survives_a_save_and_comes_back_live() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    // A building of the map and a figure at its door: the entry word is the figure that walked
    // in (0x006C84C0 writes it; ours keeps it beside the record). The record's own entry list
    // names the cell where the save carries one, else the anchor stands in.
    let (building, entry) = world
        .rts
        .records
        .iter()
        .find(|(_, r)| r.owner == 0)
        .map(|(id, r)| {
            let listed = r
                .carried
                .get(4..6)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .filter(|n| *n > 0)
                .and_then(|_| r.carried.get(6..14))
                .map(|e| {
                    Cell::new(
                        u16::from_le_bytes([e[0], e[1]]),
                        u16::from_le_bytes([e[2], e[3]]),
                    )
                });
            (*id, listed.unwrap_or(r.cell))
        })
        .expect("a neutral building");
    let figure = world
        .figures()
        .find(|(_, f)| !f.is_free() && !f.has_flag(sf_game::figure::figure_flags::DEAD))
        .map(|(index, _)| index)
        .expect("a figure");
    {
        let f = world.figure_mut(figure).unwrap();
        f.job.id = sf_game::JobId(3);
        f.job.target = sf_game::JobTarget {
            kind: 2,
            index: building,
            x: entry.x,
            y: entry.y,
        };
    }
    world.set_entry_claim(building, entry, figure);
    let want = world.rts.entry_claims.clone();

    let written = session.save(&world).unwrap();
    // SAVE-01-T56 / SAV-08: the claim also rides in the record's own vector in chunk `0x0A`, the
    // engine's home (0x006C84C0), so the original sees it. Read the word back from the file.
    let file = sf_save::SaveFile::parse(&written).unwrap();
    let dump = file.dump(session.dump_name()).unwrap();
    let chunk = dump.chunk(0x0A, 0).expect("the building table");
    let (_, listed) = sf_gamesave::rtssave::read_buildings(&chunk.payload).unwrap();
    let saved = listed.get(&building).expect("the claimed building");
    let n = saved
        .carried
        .get(4..6)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .unwrap_or(0);
    let mut word = None;
    for k in 0..usize::from(n) {
        let at = 6 + k * 7;
        let Some(e) = saved.carried.get(at..at + 7) else {
            break;
        };
        let cell = (
            u16::from_le_bytes([e[0], e[1]]),
            u16::from_le_bytes([e[2], e[3]]),
        );
        if cell == (entry.x, entry.y) {
            word = Some(u16::from_le_bytes([e[5], e[6]]));
        }
    }
    assert_eq!(
        word,
        Some(figure),
        "the claimed entry's occupant word is the figure, in 0x0A"
    );
    let (loaded, _) = env.load(&written);
    assert_eq!(
        loaded.rts.entry_claims, want,
        "the claimed entry comes back for its figure"
    );
    assert_eq!(
        loaded.sync_report(),
        world.sync_report(),
        "the claim is the world's state, not a view"
    );
}

/// SAVE-01-T55 / SAVE-01-T56: a save written before SAVE-01-T56 (its fall dropped the record's
/// owner, so chunk `0x0A` does not list the ruin) and a retail save taken inside the sink window
/// leave the fallen building's blocked footprint in the cell array. The load clears it (the
/// teardown's rule, 0x006DAA30), so such an old save does not come back with an invisible wall. A
/// save of this build lists the ruin until its teardown (the next test), so its footprint is the
/// engine's: kept until the teardown.
#[test]
fn a_building_that_fell_before_the_save_leaves_no_blocked_ground() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    // The map's first building belongs to the player and has life: the destroy command runs the
    // engine's fall on it.
    let building = world
        .rts
        .records
        .iter()
        .find(|(_, r)| r.owner == 0)
        .map(|(id, _)| *id)
        .expect("a neutral building");
    let rec = world.rts.records.get_mut(&building).unwrap();
    rec.owner = 1;
    rec.build_up = rec.build_max;
    rec.health = 10;
    let cell = rec.cell;
    let kind = rec.kind;
    let angle = rec.angle;
    assert!(world.destroy_own_building(1, building), "the fall runs");
    let cells: Vec<Cell> = world
        .building_cells(kind, angle)
        .into_iter()
        .filter_map(|(dx, dy, _)| {
            Some(Cell::new(
                u16::try_from(i32::from(cell.x) + dx).ok()?,
                u16::try_from(i32::from(cell.y) + dy).ok()?,
            ))
        })
        .collect();
    assert!(
        cells
            .iter()
            .any(|c| world.grid.flags(*c) & sf_game::map::cell_flags::BLOCKED != 0),
        "the fallen building still blocks its ground while it sinks"
    );
    // The old build's state: the record and its table row went at the fall (only the extras
    // image kept the sink window), so the written `0x0A` does not list the building.
    world.rts.records.remove(&building);
    world.buildings.remove(building);
    let written = session.save(&world).unwrap();
    let (back, _) = env.load(&written);
    assert!(
        !back.rts.records.contains_key(&building),
        "a fallen building is gone after the load"
    );
    assert!(
        cells
            .iter()
            .all(|c| back.grid.flags(*c) & sf_game::map::cell_flags::BLOCKED == 0),
        "and its ground is walkable again"
    );
}

/// SAVE-01-T56 / SIM-02: a building that is sinking when the player saves keeps sinking after the
/// load. The fall (0x006D85E0) never writes the record's owner word; the record stays until the
/// teardown (0x006DAA30), so the engine's writer (0x006C7F10) lists the ruin in chunk `0x0A` with
/// its owner and life 0, and a load continues the sink. The sink's fraction (`2 t / 60 - 1`, the
/// draw's 0x0089D4B0) comes from the teardown tick the extras image carries: at the save's tick it
/// is the same fraction, N ticks later a later one. At the teardown the record, its script row and
/// its footprint go.
#[test]
fn a_building_that_is_sinking_at_the_save_keeps_sinking_after_the_load() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    let building = world
        .rts
        .records
        .iter()
        .find(|(_, r)| r.owner == 0)
        .map(|(id, _)| *id)
        .expect("a neutral building");
    let cell = world.rts.records[&building].cell;
    // The player owns it, whole and complete, then orders it down: the fall's 60-tick window.
    assert!(
        world.change_building_owner(cell, 1),
        "the building changes hands"
    );
    {
        let rec = world.rts.records.get_mut(&building).unwrap();
        rec.flags |= sf_game::rts::construction::building_flags::COMPLETE;
        rec.build_up = rec.build_max;
        rec.health = 10;
    }
    assert!(world.destroy_own_building(1, building), "the fall runs");
    let mut planner = sf_game::world::GridPlanner;
    for _ in 0..15 {
        world.step(&mut planner);
    }
    let due = world
        .rts
        .falling
        .get(&building)
        .copied()
        .expect("inside the window");
    let saved_tick = world.tick;
    assert!(saved_tick < due, "the save is inside the sink window");
    // The engine's fraction: elapsed from the fall over the 60 ticks, 1 at the fall, 0 halfway.
    let fraction = |tick: u64| {
        let fall = due.saturating_sub(sf_game::rts::assault::TEARDOWN_DELAY);
        let elapsed = tick
            .saturating_sub(fall)
            .min(sf_game::rts::assault::TEARDOWN_DELAY);
        1.0 - 2.0 * elapsed as f32 / 60.0
    };
    let before = fraction(saved_tick);
    assert!(before > 0.0 && before < 1.0, "mid-sink");
    let written = session.save(&world).unwrap();
    // The engine's own home for the ruin: chunk `0x0A` lists it with its owner and life 0.
    let file = sf_save::SaveFile::parse(&written).unwrap();
    let dump = file.dump(session.dump_name()).unwrap();
    let chunk = dump.chunk(0x0A, 0).expect("the building table");
    let (_, listed) = sf_gamesave::rtssave::read_buildings(&chunk.payload).unwrap();
    let ruin = &listed[&building];
    assert_eq!(
        (ruin.owner, ruin.health),
        (1, 0),
        "the sinking record rides in 0x0A with its owner and life 0"
    );
    let (mut back, _) = env.load(&written);
    assert_eq!(back.tick, saved_tick, "the load is the save's step");
    assert_eq!(
        back.rts.falling.get(&building),
        Some(&due),
        "the window's teardown is the save's"
    );
    let r = back.rts.records.get(&building).expect("the ruin is back");
    assert_eq!((r.owner, r.health), (1, 0));
    assert_eq!(
        fraction(back.tick),
        before,
        "the same tick draws the same fraction"
    );
    assert!(
        back.buildings.get(building).is_some_and(|b| b.owner == 1),
        "the script table lists the ruin through the window"
    );
    for _ in 0..10 {
        back.step(&mut planner);
    }
    assert_eq!(back.tick, saved_tick + 10);
    assert_eq!(
        back.rts.falling.get(&building),
        Some(&due),
        "the teardown tick did not move"
    );
    assert!(
        fraction(back.tick) < before,
        "ten ticks on, the building has sunk further"
    );
    assert!(
        back.rts.records.contains_key(&building),
        "still inside the window"
    );
    while back.tick < due {
        back.step(&mut planner);
    }
    assert!(
        !back.rts.records.contains_key(&building),
        "the teardown frees the record"
    );
    assert!(!back.rts.falling.contains_key(&building));
    assert!(back.buildings.get(building).is_none(), "and its script row");
}

/// SAVE-01-61: a figure walking to a slot of a special is written into that cell's
/// occupant word of `0x33`; the word survives a load and the next save, and is zeroed when the
/// figure's job on the special is gone.
#[test]
fn a_slot_reservation_is_written_into_the_cell_word() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let chunk = |file: &[u8], base: u16| -> Vec<u8> {
        let file = sf_save::SaveFile::parse(file).unwrap();
        let dump = file.dump("000_Greyfell.sav").unwrap();
        dump.chunks
            .iter()
            .find(|c| c.base_id == base)
            .map(|c| c.payload.clone())
            .unwrap()
    };
    let words = |file: &[u8]| sf_gamesave::rtssave::slot_words(&chunk(file, 0x33)).unwrap();
    let queues = |file: &[u8]| sf_gamesave::rtssave::slot_queues(&chunk(file, 0x33)).unwrap();
    let (mut world, session) = env.load(&bytes);
    let source = words(&bytes);
    assert!(
        source.iter().all(|c| c.3 == 0),
        "the retail words are all 0"
    );
    let &(object, x, y, _) = source.iter().find(|c| c.0 == 1718).unwrap();
    // The slot's index in the object's own cell list: the claim writes it into x-data `0x2E`.
    let index = source
        .iter()
        .filter(|c| c.0 == object)
        .position(|c| c.1 == x && c.2 == y)
        .and_then(|p| u16::try_from(p).ok())
        .unwrap();
    // A figure the source gave **no** x-data packet: the claim allocates one and key `0x2E` is
    // its first entry. (A worker's packet holds its six keys already; the save's packet has six
    // slots, so such a figure cannot carry the index - the same limit the format has.) The
    // record's job area names its packet at `image + 521 + 26`.
    let stream = sf_game::savegame::FigureStream::parse(&chunk(&bytes, 0x10)).unwrap();
    let packet_key = |figure: u16| -> u16 {
        stream
            .records
            .get(&figure)
            .map(|f| u16::from_le_bytes([f.image[547], f.image[548]]))
            .unwrap_or(0)
    };
    let walker = world
        .figures()
        .find(|(i, f)| {
            packet_key(*i) == 0 && !f.is_free() && !f.has_flag(sf_game::figure::figure_flags::DEAD)
        })
        .map(|(i, _)| i)
        .unwrap();
    let before = world.figure(walker).unwrap().job;
    let job = &mut world.figure_mut(walker).unwrap().job;
    job.target = sf_game::job::JobTarget {
        kind: 3,
        index: object,
        x: 0,
        y: 0,
    };
    job.walk_to = (x, y);
    // The walk to a monument under attack: the job whose x-data group holds the key.
    job.id = sf_game::job::JobId::WALK_TO_ATTACK_MONUMENT;

    let written = session.save(&world).unwrap();
    let held: Vec<_> = words(&written).into_iter().filter(|c| c.3 != 0).collect();
    assert_eq!(held, vec![(object, x, y, walker)]);
    // The object's figure queue (0x00754BE0) holds the figure while its job targets the
    // special, and its packet carries the slot index (0x0070094A, key 0x2E).
    let queue = queues(&written)
        .into_iter()
        .find(|(o, _)| *o == object)
        .map(|(_, q)| q)
        .unwrap();
    assert_eq!(queue, vec![walker], "the figure is queued at the special");
    // The saved figure record names the packet the save gave it; key `0x2E` carries the index.
    let packet = |file: &[u8]| -> u16 {
        let stream = sf_game::savegame::FigureStream::parse(&chunk(file, 0x10)).unwrap();
        let image = stream.records.get(&walker).unwrap();
        u16::from_le_bytes([image.image[547], image.image[548]])
    };
    assert_ne!(packet(&written), 0, "the claim's figure got a packet");
    assert_eq!(
        sf_gamesave::rtssave::xdata_word(&chunk(&written, 0x18), packet(&written), 0x2E),
        Some(index),
        "the claim's slot index is the key 0x2E"
    );
    let (mut back, again) = env.load(&written);
    assert_eq!(
        words(&again.save(&back).unwrap()),
        words(&written),
        "the word comes back with the figure's job"
    );

    back.figure_mut(walker).unwrap().job = before;
    let left = again.save(&back).unwrap();
    assert_eq!(words(&left), source, "a figure that left holds no slot");
    assert_eq!(
        queues(&left)
            .into_iter()
            .find(|(o, _)| *o == object)
            .map(|(_, q)| q),
        Some(Vec::new()),
        "the teardown takes the figure off the queue"
    );
    assert_eq!(
        sf_gamesave::rtssave::xdata_word(&chunk(&left, 0x18), packet(&left), 0x2E),
        None,
        "leaving the job's x-data group takes the key 0x2E with it (0x006DF6E0)"
    );
}

/// PATH-01-14: a save without our extras image takes its node graph from chunk `0x34` - the
/// engine's own in-place table - instead of rebuilding it from the cells, so the numbers its
/// stored routes name still mean the same nodes.
#[test]
fn a_retail_saves_chunk_34_node_graph_is_read() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell start.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (world, session) = env.load(&bytes);
    let file = sf_save::SaveFile::parse(&bytes).unwrap();
    let dump = file.dump(session.dump_name()).unwrap();
    let chunk = dump.chunks.iter().find(|c| c.base_id == 0x34).unwrap();
    let lane = sf_save::gdoffsets::GdOffsetsLane::decode(&chunk.payload).unwrap();
    assert!(
        lane.closes_exactly(),
        "the retail table closes on its bytes"
    );
    assert_eq!(
        world.quads.nodes().len(),
        lane.records.len(),
        "the world's graph is the save's table"
    );
    assert_eq!(world.quads.free_nodes().len(), lane.pairs.len());
    for (node, record) in world.quads.nodes().iter().zip(&lane.records) {
        assert_eq!(
            (node.size, node.x, node.y, node.sector),
            (
                record.node_size,
                record.tile_x,
                record.tile_y,
                record.sector
            )
        );
    }
    let built = sf_game::quad::QuadTree::build(&world.grid);
    assert_ne!(
        world.quads.nodes().len(),
        built.nodes().len(),
        "the game's tree is not a rebuild of the saved cells (it has {} nodes, a build {})",
        world.quads.nodes().len(),
        built.nodes().len()
    );
}

/// RTS-01-129 against the original's own game: every building the player placed during
/// T-001 stands on cells that had all eight path bits in the start save - the footprint test's
/// last per-cell condition (0x006D7D30, byte `+0x1118E == 0xFF`).
#[test]
fn every_building_placed_in_t001_stood_on_cells_open_all_round() {
    let (Some(env), Some(start), Some(main)) = (
        env(),
        save("Grarg~000_Greyfell start.sav"),
        save("Grarg~000_Greyfell.sav"),
    ) else {
        println!("skip: install, corpus or the T-001 saves absent");
        return;
    };
    let (start, _) = env.load(&start);
    let (main, _) = env.load(&main);
    let (mut sites, mut cells) = (0, 0);
    for (i, r) in main.rts.records.iter().filter(|(_, r)| r.owner == 1) {
        if start.rts.records.contains_key(i) {
            continue;
        }
        sites += 1;
        for (dx, dy, _) in main.building_cells(r.kind, r.angle) {
            let at = Cell::new(
                (i32::from(r.cell.x) + dx) as u16,
                (i32::from(r.cell.y) + dy) as u16,
            );
            let state = start.grid.cell(at).unwrap();
            assert!(
                state.open_all_round(),
                "building {i} (type {}) at {:?}: cell {at:?} had path bits {:#04x}",
                r.kind,
                r.cell,
                state.path_bits
            );
            cells += 1;
        }
    }
    assert_eq!((sites, cells), (11, 384));
}

/// RTS-01-121: the attack-anything byte (command `0xFB8`'s third) rides the kind-2 job record's
/// flags word, so a save writes it with the running order and a load reads it back. The blow
/// reads the same word (`World::building_swing`), so a forced order on the player's own building
/// is still a forced one after a reload.
#[test]
fn a_forced_building_orders_byte_survives_a_save_and_a_load() {
    use sf_game::job::job_flags;
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    // A standing building of the player's and an armed, live figure of the player's: the order
    // needs the shared preamble's weapon band (0x006B3050), so the pair is tried until one
    // accepts (a worker or a civilian could not order it at all, RTS-01-123).
    let figures: Vec<u16> = world
        .figures()
        .filter(|(_, f)| {
            f.owner == 1
                && !f.is_free()
                && !f.has_flag(sf_game::figure::figure_flags::DEAD)
                && ((f.melee.min_range != 0 && f.melee.max_range != 0)
                    || (f.ranged.min_range != 0 && f.ranged.max_range != 0))
        })
        .map(|(i, _)| i)
        .collect();
    let buildings: Vec<u16> = world
        .rts
        .records
        .iter()
        .filter(|(_, r)| r.owner == 1 && r.health > 0)
        .map(|(i, _)| *i)
        .collect();
    let mut picked = None;
    'pair: for &figure in &figures {
        for &building in &buildings {
            if world.issue(
                figure,
                sf_game::Order::AttackBuilding {
                    building,
                    all: true,
                },
                sf_game::OrderMode::Now,
            ) {
                picked = Some((figure, building));
                break 'pair;
            }
        }
    }
    let (figure, _building) = picked.expect("a forced own-building order is accepted");
    let written = session.save(&world).unwrap();
    let (mut back, back_session) = env.load(&written);
    let f = back.figure(figure).expect("the figure comes back");
    assert_eq!(
        f.next_job.id,
        sf_game::JobId::WALK_TO_ATTACK_BUILDING,
        "the figure has not stepped yet: the order waits in the pending record"
    );
    assert!(
        f.next_job.flags & job_flags::ATTACK_ANYTHING != 0,
        "the pending record keeps the order's byte through the save"
    );
    // The pending record takes over when the current job's step allows (FIG-JOB-04); the byte
    // goes with it into the running job.
    let mut steps = 0;
    while back
        .figure(figure)
        .is_some_and(|f| f.job.id != sf_game::JobId::WALK_TO_ATTACK_BUILDING)
        && steps < 200
    {
        back.step(&mut sf_game::GridPlanner);
        steps += 1;
    }
    let f = back.figure(figure).expect("the figure stays");
    assert_eq!(
        f.job.id,
        sf_game::JobId::WALK_TO_ATTACK_BUILDING,
        "the order runs after {steps} steps"
    );
    assert!(
        f.job.flags & job_flags::ATTACK_ANYTHING != 0,
        "the running job keeps the byte"
    );
    // A save of that running order keeps it too.
    let written = back_session.save(&back).unwrap();
    let (again, _) = env.load(&written);
    let f = again.figure(figure).expect("the figure remains");
    assert!(
        f.job.flags & job_flags::ATTACK_ANYTHING != 0,
        "the running order's byte survives a second save and load"
    );
}
