// SPDX-License-Identifier: GPL-3.0-or-later
//! The object table survives a load (SAVE-01-T3): the save carries the world's current object
//! table, so an object a script changed, placed or removed stands the same way again.
//!
//! Needs the install (`SPELLFORCE_INSTALL`) and the T-001 saves; skips when either is absent.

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
    let footprints = Arc::new(FootprintCatalog::from_database(&db));
    let rts = Arc::new(RtsCatalog::from_database(&db));
    Some(Env {
        install,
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

fn dump_of(bytes: &[u8]) -> sf_save::Dump {
    let file = sf_save::SaveFile::parse(bytes).unwrap();
    let name = file
        .dump_names()
        .into_iter()
        .find(|n| n.to_ascii_lowercase().contains("greyfell"))
        .unwrap();
    file.dump(&name).unwrap()
}

#[test]
fn an_unchanged_world_writes_its_source_save() {
    let (Some(env), Some(main_bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 saves absent");
        return;
    };
    let (world, session) = env.load(&main_bytes);
    let written = session.save(&world).unwrap();
    assert!(
        written == main_bytes,
        "an unchanged world writes the source save"
    );
}

#[test]
fn a_changed_object_survives_a_save_and_a_load() {
    let (Some(env), Some(levelup_bytes)) = (env(), save("Grarg~000_Greyfell levelup.sav")) else {
        println!("skip: install, corpus or the T-001 saves absent");
        return;
    };
    let (mut world, session) = env.load(&levelup_bytes);
    // A script opens a gate: a map-placed misc object takes a new type (the P101 case,
    // `ChangeObject`).
    let cell = world
        .map_objects
        .iter()
        .find(|o| {
            sf_game::objects::is_misc(o.kind)
                && !sf_game::objects::is_special(o.kind)
                && sf_game::rts::Deposit::of_type(o.kind).is_none()
        })
        .map(|o| o.cell)
        .expect("the map places a misc object");
    assert!(world.map_objects.change(cell, 803, None), "the gate opens");
    assert_eq!(world.map_objects.at(cell).map(|o| o.kind), Some(803));
    let written = session.save(&world).unwrap();

    // The saved row carries the new type with the row's other bytes (flags, rect, packet).
    let (_, rows) =
        sf_gamesave::depositsave::object_rows(&dump_of(&written).chunk(0x12, 0).unwrap().payload);
    let (_, source_rows) = sf_gamesave::depositsave::object_rows(
        &dump_of(&levelup_bytes).chunk(0x12, 0).unwrap().payload,
    );
    assert_eq!(rows.len(), source_rows.len(), "a change adds no row");
    let row = rows
        .iter()
        .find(|r| r.cell == cell)
        .expect("the row stands");
    assert_eq!(row.kind, 803);
    assert_eq!(
        row.angle,
        source_rows.iter().find(|r| r.cell == cell).unwrap().angle
    );

    // The loader builds the world's table from the saved rows: the gate stands open.
    let (back, _) = env.load(&written);
    assert_eq!(back.map_objects.at(cell).map(|o| o.kind), Some(803));
    assert_eq!(back.map_objects.at(cell).map(|o| o.angle), Some(row.angle));
    assert_eq!(back.map_objects.len(), world.map_objects.len());

    // And a resave of the reloaded world is byte-identical to what was loaded.
    let (_, back_session) = env.load(&written);
    let again = back_session.save(&back).unwrap();
    assert_eq!(again, written, "the reload writes the same file");
}

#[test]
fn a_removed_object_stays_removed_and_a_placed_one_stands() {
    let (Some(env), Some(levelup_bytes)) = (env(), save("Grarg~000_Greyfell levelup.sav")) else {
        println!("skip: install, corpus or the T-001 saves absent");
        return;
    };
    let (mut world, session) = env.load(&levelup_bytes);
    let (cell, kind) = world
        .map_objects
        .iter()
        .find(|o| {
            sf_game::objects::is_misc(o.kind)
                && !sf_game::objects::is_special(o.kind)
                && sf_game::rts::Deposit::of_type(o.kind).is_none()
        })
        .map(|o| (o.cell, o.kind))
        .expect("the map places a misc object");
    assert!(
        world.map_objects.set(cell, kind, 0, true, false),
        "the prop goes"
    );
    // A script places a misc object on a free cell (`SetObject`).
    let new_cell = Cell::new(cell.x.saturating_sub(30), cell.y);
    assert!(
        world.map_objects.set(new_cell, 805, 45, false, false),
        "the placement takes"
    );
    let written = session.save(&world).unwrap();
    let rows =
        sf_gamesave::depositsave::object_rows(&dump_of(&written).chunk(0x12, 0).unwrap().payload).1;
    assert!(
        rows.iter().all(|r| r.cell != cell),
        "the removed object's row is gone"
    );
    let added = rows
        .iter()
        .find(|r| r.cell == new_cell)
        .expect("the new row");
    assert_eq!((added.kind, added.angle), (805, 45));

    let (back, _) = env.load(&written);
    assert!(back.map_objects.at(cell).is_none(), "the prop stays gone");
    let placed = back.map_objects.at(new_cell).expect("the placement stands");
    assert_eq!((placed.kind, placed.angle, placed.id), (805, 45, added.id));
}

/// An unchanged world whose RTS state was never applied (a session used for figures, cells and
/// clock only) still writes its source save: the object table is carried, not rewritten.
#[test]
fn an_unchanged_load_without_the_rts_state_writes_the_source_save() {
    let Some(env) = env() else {
        println!("skip: install or corpus absent");
        return;
    };
    for name in [
        "Grarg~000_Greyfell.sav",
        "Grarg~000_Greyfell levelup.sav",
        "Grarg~000_Greyfell start.sav",
    ] {
        let Some(bytes) = save(name) else {
            continue;
        };
        let corpus = env.corpus.clone();
        let read_map = move |path: &str| {
            let rel = path.replace('\\', "/");
            std::fs::read(corpus.join(rel)).ok()
        };
        let ctx = LoadContext {
            jobs: env.jobs.clone(),
            footprints: Some(&env.footprints),
            map_bytes: &read_map,
        };
        let (world, session) = load(&bytes, &ctx).unwrap();
        let written = session.save(&world).unwrap();
        assert_eq!(written, bytes, "{name}: the unchanged save is the source");
    }
}

/// A load with no RTS state that is then stepped still keeps the chunks the world does not
/// model (`0x12`, `0x18`) as the source's.
#[test]
fn a_stepped_world_keeps_the_source_object_and_resource_chunks() {
    let (Some(env), Some(bytes)) = (env(), save("Grarg~000_Greyfell levelup.sav")) else {
        println!("skip: install, corpus or the T-001 saves absent");
        return;
    };
    let corpus = env.corpus.clone();
    let read_map = move |path: &str| {
        let rel = path.replace('\\', "/");
        std::fs::read(corpus.join(rel)).ok()
    };
    let ctx = LoadContext {
        jobs: env.jobs.clone(),
        footprints: Some(&env.footprints),
        map_bytes: &read_map,
    };
    let (mut world, session) = load(&bytes, &ctx).unwrap();
    for _ in 0..200 {
        world.step(&mut sf_game::GridPlanner);
    }
    let written = session.save(&world).unwrap();
    let (a, b) = (dump_of(&bytes), dump_of(&written));
    for id in [0x12u16, 0x18] {
        let (x, y) = (a.chunk(id, 0), b.chunk(id, 0));
        let (Some(x), Some(y)) = (x, y) else {
            panic!("chunk {id:#x} missing");
        };
        assert_eq!(
            x.payload,
            y.payload,
            "chunk {id:#x} after 200 steps: versions {} vs {}, lengths {} vs {}",
            x.version,
            y.version,
            x.payload.len(),
            y.payload.len()
        );
    }
}

/// The retail Campaign3 autosave holds the platform dumps of the campaign-3 maps the player
/// played (P201 Blackwater Coast … P209 Kathai) — exactly the maps whose machines change
/// objects. Its object tables prove the engine writes the world's current rows: a gate a script
/// opened has the row's new type, a prop it removed is gone. The header's second word is the
/// engine's map-placement count (ours matches it on Greyfell, P201, P202, P204 and P205; P203,
/// P207 and P209 place more records than our filter derives — a pre-existing placement gap), the
/// third word is the live row count.
#[test]
fn the_retail_campaign3_save_carries_script_changed_objects() {
    let Some(env) = env() else {
        println!("skip: install or corpus absent");
        return;
    };
    let save = env
        .install
        .join("save")
        .join("campaign3")
        .join("MicRaving~AUTOSAVE.sav");
    let Ok(bytes) = std::fs::read(&save) else {
        println!("skip: {save:?} absent");
        return;
    };
    let file = sf_save::SaveFile::parse(&bytes).unwrap();
    let mut maps = 0usize;
    let mut placement_counts_match = 0usize;
    let mut changed = Vec::new();
    let mut removed = 0usize;
    let mut unmatched = 0usize;
    let mut rects_checked = 0usize;
    let mut rects_wrong = Vec::new();
    for name in file.dump_names() {
        let Ok(dump) = file.dump(&name) else {
            continue;
        };
        let Some(map_chunk) = dump.chunk(0x1C, 0) else {
            continue;
        };
        let mut cursor = sf_io::bytes::Cursor::new(&map_chunk.payload);
        let Ok(path) = sf_save::wstr::WStr::read(&mut cursor) else {
            continue;
        };
        let rel = path.text().replace('\\', "/");
        let Ok(map_bytes) = std::fs::read(env.corpus.join(&rel)) else {
            continue;
        };
        let Ok(doc) = sf_map::MapDocument::parse(&map_bytes) else {
            continue;
        };
        let Some(objects) = dump.chunk(0x12, 0).filter(|c| c.version == 5) else {
            continue;
        };
        let (header, rows) = sf_gamesave::depositsave::object_rows(&objects.payload);
        maps += 1;
        // In id order; the third word is the live count.
        let mut last = 0u16;
        for r in &rows {
            assert!(r.id > last, "{name}: rows out of id order at {}", r.id);
            last = r.id;
        }
        assert_eq!(
            u32::from(header[2]),
            rows.len() as u32,
            "{name}: the live count"
        );
        let derived = sf_game::MapObjectTable::from_map(&doc);
        if header[1] as usize == derived.len() {
            placement_counts_match += 1;
        }
        // The objects by anchor cell (the ids drift from ours where the map filter places fewer
        // records than the engine).
        let at: std::collections::BTreeMap<sf_game::Cell, u16> =
            derived.iter().map(|o| (o.cell, o.kind)).collect();
        for r in &rows {
            let Some(&kind) = at.get(&r.cell) else {
                // The cell is not in our map table: a script placement (or a record our filter
                // does not place).
                unmatched += 1;
                continue;
            };
            if kind == r.kind {
                continue;
            }
            changed.push((name.clone(), r.id, kind, r.kind));
            // A changed type with an outline: the row's rect is the new shape's bounding box
            // around the anchor — the rule the fresh writer derives.
            if let Some(shape) = env.footprints.objects.get(&r.kind) {
                if shape.outline_count > 0 && shape.flags & 1 == 0 {
                    let (mut x0, mut y0, mut x1, mut y1) = (0i32, 0i32, 0i32, 0i32);
                    for (dx, dy, bits) in shape.mask(r.angle).cells() {
                        if bits & sf_game::footprint::mask_bits::SOLID != 0 {
                            x0 = x0.min(dx);
                            y0 = y0.min(dy);
                            x1 = x1.max(dx);
                            y1 = y1.max(dy);
                        }
                    }
                    let at_cell =
                        |base: u16, d: i32| u16::try_from(i32::from(base) + d).unwrap_or(base);
                    let want = [
                        at_cell(r.cell.x, x0),
                        at_cell(r.cell.y, y0),
                        at_cell(r.cell.x, x1),
                        at_cell(r.cell.y, y1),
                    ];
                    if r.rect(&objects.payload) == Some(want) {
                        rects_checked += 1;
                    } else {
                        rects_wrong.push((
                            name.clone(),
                            r.id,
                            r.kind,
                            r.rect(&objects.payload),
                            want,
                        ));
                    }
                }
            }
        }
        removed += derived
            .iter()
            .filter(|o| !rows.iter().any(|r| r.cell == o.cell))
            .count();
    }
    println!(
        "campaign3: {maps} dumps, placement counts equal on {placement_counts_match}, {} changed rows ({rects_checked} rects follow the new shape), {removed} removed, {unmatched} rows outside our table",
        changed.len(),
    );
    for c in changed.iter().take(10) {
        println!("  changed {c:?}");
    }
    for b in rects_wrong.iter().take(6) {
        println!("  rect mismatch {b:?}");
    }
    assert!(maps >= 8, "the campaign-3 autosave holds the played maps");
    assert!(
        !changed.is_empty(),
        "the retail save holds no script-changed object to compare"
    );
    assert!(
        rects_wrong.is_empty(),
        "a changed object's rect is not its new shape's box"
    );
}

fn by_script(w: &World, script_id: u32) -> Option<&sf_game::MapObject> {
    w.map_objects.iter().find(|o| o.script_id == script_id)
}

#[test]
fn the_dialog_flag_survives_a_load_and_a_save() {
    let (Some(env), Some(main_bytes)) = (env(), save("Grarg~000_Greyfell start.sav")) else {
        println!("skip: install, corpus or the T-001 saves absent");
        return;
    };
    // Flag byte bit 8 (CAMPAIGN-WALK-05 3): the cave n4879 and the gravestones n3322-n3324 carry
    // it in the retail save, the cave n4802 and the gates 2114/2435 do not.
    let (world, session) = env.load(&main_bytes);
    for id in [4879, 3322, 3323, 3324] {
        assert!(
            by_script(&world, id).is_some_and(|o| o.dialog),
            "object {id} has a dialog after the load"
        );
    }
    assert!(
        by_script(&world, 4802).is_some_and(|o| !o.dialog),
        "the cave n4802 has none"
    );
    for id in [2114, 2435] {
        assert!(
            by_script(&world, id).is_none_or(|o| !o.dialog),
            "gate {id} has none"
        );
    }
    // A save and a load again keep the marks.
    let written = session.save(&world).unwrap();
    let (again, _) = env.load(&written);
    let marks = |w: &World| {
        w.map_objects
            .iter()
            .filter(|o| o.dialog)
            .map(|o| o.id)
            .collect::<Vec<_>>()
    };
    assert!(!marks(&world).is_empty());
    assert_eq!(marks(&world), marks(&again));
}

#[test]
fn respawns_formations_and_order_queues_survive_a_save_and_a_load() {
    let (Some(env), Some(main_bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 saves absent");
        return;
    };
    let (mut world, session) = env.load(&main_bytes);
    // The retail save holds none of the three: an unchanged world writes the source (above).
    assert!(world.formations.is_empty() && world.pending_respawns().is_empty());
    let ids: Vec<u16> = world
        .figures()
        .filter(|(_, f)| f.owner != 0 && !f.is_free())
        .map(|(i, _)| i)
        .take(3)
        .collect();
    assert_eq!(ids.len(), 3);
    assert!(world.toggle_formation(&ids, 3));
    world.set_pending_respawns(vec![sf_game::campaign::PendingRespawn {
        player: 1,
        due: world.tick + 150,
        requested: false,
    }]);
    let job = |x, y| sf_game::JobRecord {
        id: sf_game::JobId::GOTO,
        walk_to: (x, y),
        ..sf_game::JobRecord::default()
    };
    let first = ids[0];
    world
        .figure_mut(first)
        .unwrap()
        .order_queue
        .extend([job(100, 101), job(110, 111)]);

    let written = session.save(&world).unwrap();
    assert_ne!(written, main_bytes, "the extras reach the file");
    let (again, session2) = env.load(&written);
    assert_eq!(again.pending_respawns(), world.pending_respawns());
    let (a, b) = (
        world.formations.iter().next().unwrap(),
        again.formations.iter().next().unwrap(),
    );
    assert_eq!((a.id, a.kind, &a.members), (b.id, b.kind, &b.members));
    for i in &ids {
        assert_eq!(again.figure(*i).unwrap().formation, a.id);
    }
    assert_eq!(
        again.figure(first).unwrap().order_queue,
        world.figure(first).unwrap().order_queue
    );
    // And the reloaded world resaves to the same bytes.
    assert!(session2.save(&again).unwrap() == written);
}

/// A save taken while the avatar is dead (SAVE-01-20: a save needs a running platform, not a
/// living avatar) keeps the death and its respawn entry, so the load still brings the avatar
/// back after the engine's heartbeat, and a placement at once once the screen is closed.
#[test]
fn a_save_taken_while_the_avatar_is_dead_respawns_after_a_load() {
    let (Some(env), Some(main_bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 saves absent");
        return;
    };
    let (mut world, session) = env.load(&main_bytes);
    // The app sets the platform from the map path on load (apps/openforce/src/saves.rs); the
    // bind point of the respawn is on that platform (Greyfell: 63).
    world.platform = 63;
    let hero = world.avatar().expect("the save has an avatar");
    world.deal_damage(0, hero, 0x7FFF);
    world.step(&mut sf_game::GridPlanner);
    assert!(world
        .figure(hero)
        .unwrap()
        .has_flag(sf_game::figure::figure_flags::DEAD));
    assert_eq!(world.pending_respawns().len(), 1);

    let written = session.save(&world).unwrap();
    let (mut again, _) = env.load(&written);
    again.platform = 63;
    let f = again.figure(hero).unwrap();
    assert!(
        f.has_flag(sf_game::figure::figure_flags::DEAD),
        "still dead"
    );
    assert_eq!(f.stats.life.current(), 0);
    assert_eq!(again.pending_respawns(), world.pending_respawns());

    // The heartbeat notice comes, then the screen's close places the avatar alive.
    for _ in 0..=again.rules.respawn_heartbeat_ticks {
        again.step(&mut sf_game::GridPlanner);
    }
    assert_eq!(again.take_respawn_notices(), vec![1]);
    assert!(again.request_respawn(1));
    again.step(&mut sf_game::GridPlanner);
    assert_eq!(
        again.take_respawned().len(),
        0,
        "the avatar enters its bindstone first (CAMPAIGN-01-16c)"
    );
    let (_, stone_cell) = again
        .avatar_waits_in(1)
        .expect("the avatar waits in the bindstone at its active point");
    assert_eq!(stone_cell, Cell::new(187, 293));
    let mut placed = 0;
    for _ in 0..3000 {
        again.monument_pass();
        let out = again.take_respawned();
        if !out.is_empty() {
            placed += out.len();
            break;
        }
    }
    assert_eq!(placed, 1, "the avatar is placed");
    let f = again.figure(hero).unwrap();
    assert!(!f.has_flag(sf_game::figure::figure_flags::DEAD));
    assert_eq!(f.stats.life.current(), i32::from(f.stats.life.max()));
}
