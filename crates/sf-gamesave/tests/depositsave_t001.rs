// SPDX-License-Identifier: GPL-3.0-or-later
//! The resource deposits of the T-001 saves (RTS-01-16): the main save's deposits, regrowth
//! counter and tree list load into the world; an unchanged world writes the same file; and the
//! level-up save written with the main save's deposits (six more trees used up, the amounts,
//! fractions and the tree list of step 11484) gives the main save's object table, regrowth map,
//! tree list, tile object lists and deposit values byte for byte.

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
use sf_game::rts::{Deposit, RtsCatalog};
use sf_game::{JobTable, World};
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

fn dump_of(bytes: &[u8]) -> sf_save::Dump {
    let file = sf_save::SaveFile::parse(bytes).unwrap();
    let name = file
        .dump_names()
        .into_iter()
        .find(|n| n.to_ascii_lowercase().contains("greyfell"))
        .unwrap();
    file.dump(&name).unwrap()
}

/// The object lists (the third of each sector's four) of a `0x08` chunk.
fn object_lists(payload: &[u8]) -> Vec<Vec<u16>> {
    let word = |at: usize| u16::from_le_bytes([payload[at], payload[at + 1]]);
    let mut out = Vec::new();
    let mut at = 0;
    for _ in 0..128 * 128 {
        for list in 0..4 {
            let n = usize::from(word(at));
            let items: Vec<u16> = (0..n).map(|i| word(at + 2 + 2 * i)).collect();
            at += 2 + 2 * n;
            if list == 2 {
                out.push(items);
            }
        }
    }
    out
}

/// The deposits' `(id, amount, max, size)` as the save's own reader gives them.
fn deposit_values(dump: &sf_save::Dump) -> Vec<(u16, u16, u16, u8)> {
    let mut w = World::new(sf_game::MapGrid::flat(8), JobTable::from_millis(&[]));
    let (_, rows) = sf_gamesave::depositsave::object_rows(&dump.chunk(0x12, 0).unwrap().payload);
    for r in rows.iter().filter(|r| Deposit::of_type(r.kind).is_some()) {
        w.rts.objects.resources.insert(
            r.id,
            sf_game::rts::ResourceObject::placed(r.kind, r.cell, r.angle, 0),
        );
    }
    sf_gamesave::depositsave::apply(dump, &mut w);
    w.rts
        .objects
        .resources
        .iter()
        .map(|(id, o)| (*id, o.amount, o.max, o.size))
        .collect()
}

/// A deposit the world makes after the map - a tree grown back (0x006C0560), a farmer's field
/// (0x006C0180) - is one object: a row of the object table and a resource-data packet
/// (0x006C0260), the amounts, max and size in the packet. A save/load keeps both, and a cut or
/// removed deposit leaves both.
#[test]
fn a_deposit_the_world_added_keeps_its_totals_across_a_save() {
    let (Some(env), Some(main_bytes)) = (env(), save("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 saves absent");
        return;
    };
    let (mut world, session) = env.load(&main_bytes);
    // The first free cells a young tree and a sown field take (a young tree: size 1).
    let (tree, tree_cell) = (1..=96)
        .find_map(|x| {
            let cell = sf_game::Cell::new(x, 5);
            world.grow_tree(0x205, cell, 30, 1).map(|id| (id, cell))
        })
        .expect("a free cell for a tree");
    let (field, field_cell) = (1..=96)
        .find_map(|x| {
            let cell = sf_game::Cell::new(x, 8);
            world.sow_field(0x300, cell).map(|id| (id, cell))
        })
        .expect("a free cell for a field");
    // The gatherers take from both: the amounts change, and they must survive.
    let tree_left = world.rts.objects.take(tree, 10).expect("the tree's amount");
    let field_left = world
        .rts
        .objects
        .take(field, 10)
        .expect("the field's amount");
    let want = |id: u16| {
        let o = world.rts.objects.resources[&id];
        (o.amount, o.max, o.size)
    };
    let tree_want = want(tree);
    let field_want = want(field);
    assert_eq!((tree_want.0, field_want.0), (tree_left, field_left));
    assert!(
        tree_want.1 > tree_want.0,
        "the take changed the tree's amount"
    );
    assert_eq!(tree_want.2, 1, "a young tree");

    let written = session.save(&world).unwrap();
    let (back, back_session) = env.load(&written);
    for (id, kind, cell, (amount, max, size)) in [
        (tree, 0x205, tree_cell, tree_want),
        (field, 0x300, field_cell, field_want),
    ] {
        let row = back
            .map_objects
            .object(id)
            .unwrap_or_else(|| panic!("the row of deposit {id} came back"));
        assert_eq!((row.kind, row.cell), (kind, cell), "deposit {id}");
        let o = back
            .rts
            .objects
            .resources
            .get(&id)
            .unwrap_or_else(|| panic!("deposit {id} came back"));
        assert_eq!(
            (o.amount, o.max, o.size),
            (amount, max, size),
            "deposit {id}: its amount, max and size are the packet's"
        );
    }

    // Gathering from the reloaded world changes the amounts again, and those ride the next save.
    let mut back = back;
    back.rts.objects.take(tree, 5).expect("the tree's amount");
    let tree_after = back.rts.objects.resources[&tree].amount;
    let written = back_session.save(&back).unwrap();
    let (again, _) = env.load(&written);
    assert_eq!(
        again.rts.objects.resources[&tree].amount, tree_after,
        "the second take survived"
    );

    // A cut tree and a removed field leave both the table and the deposits (0x006BFC50).
    let mut again = again;
    again.cut_down(tree);
    again.cut_down(field);
    let written = back_session.save(&again).unwrap();
    let (end, _) = env.load(&written);
    for id in [tree, field] {
        assert!(
            end.map_objects.object(id).is_none(),
            "deposit {id}'s row left the table"
        );
        assert!(
            !end.rts.objects.resources.contains_key(&id),
            "deposit {id} left the RTS table"
        );
    }
}

#[test]
fn the_deposits_of_the_t001_saves_load_and_save_back() {
    let (Some(env), Some(main_bytes), Some(levelup_bytes)) = (
        env(),
        save("Grarg~000_Greyfell.sav"),
        save("Grarg~000_Greyfell levelup.sav"),
    ) else {
        println!("skip: install, corpus or the T-001 saves absent");
        return;
    };
    let (main, main_session) = env.load(&main_bytes);
    let objs = &main.rts.objects;
    assert_eq!(objs.regrowth_countdown, 516);
    assert_eq!(objs.last_id, 1723);
    assert_eq!(objs.trees.len(), 7);
    assert!(objs.trees.iter().all(|t| t.object == 0));
    let census = objs.census();
    assert_eq!(census.get(&Deposit::Tree), Some(&493), "7 of 500 trees cut");
    assert_eq!(census.get(&Deposit::BerryBush), Some(&103));
    assert_eq!(
        (objs.resources[&1556].amount, objs.resources[&1556].max),
        (4, 100),
        "the most worked iron vein"
    );
    assert_eq!(objs.resources[&1555].regrowth, Some(32768));
    assert!(
        main_session.save(&main).unwrap() == main_bytes,
        "an unchanged world writes the source save"
    );

    // The level-up save carried forward to the main save's deposits.
    let (mut world, session) = env.load(&levelup_bytes);
    assert_eq!(world.rts.objects.trees.len(), 1);
    let before = world.rts.objects.resources.len();
    world.rts.objects = main.rts.objects.clone();
    assert_eq!(before - world.rts.objects.resources.len(), 6);
    // The object table moves with the deposits: in the engine they are one object manager -
    // a deposit's row leaves the table with the object's teardown (0x006BFC50), so the six
    // trees the main save cut are rows of neither. The writer carries the table as it stands
    // (0x0071DB20); a world with one save's deposits and another save's rows cannot occur.
    sf_gamesave::objsave::apply(&dump_of(&main_bytes), &mut world);
    let written = session.save(&world).unwrap();
    let (ours, theirs) = (dump_of(&written), dump_of(&main_bytes));
    // The object table: the same header and the same rows; of the rows only one non-deposit
    // object's flag byte differs (1618, type 923: flag 4 set by the play between the saves).
    let (head_ours, rows_ours) =
        sf_gamesave::depositsave::object_rows(&ours.chunk(0x12, 0).unwrap().payload);
    let (head_theirs, rows_theirs) =
        sf_gamesave::depositsave::object_rows(&theirs.chunk(0x12, 0).unwrap().payload);
    assert_eq!(head_ours, head_theirs, "the object table's header");
    assert_eq!(rows_ours.len(), rows_theirs.len());
    let mut other = Vec::new();
    for (a, b) in rows_ours.iter().zip(&rows_theirs) {
        if Deposit::of_type(a.kind).is_some() {
            assert_eq!(a, b, "deposit row {}", a.id);
        } else if a != b {
            other.push(a.id);
        }
    }
    assert_eq!(other, vec![1618], "the rows play changed");
    for id in [0x13u16, 0x1B] {
        assert!(
            ours.chunk(id, 0).unwrap().payload == theirs.chunk(id, 0).unwrap().payload,
            "chunk {id:#x} equals the main save's"
        );
    }
    assert_eq!(
        object_lists(&ours.chunk(0x08, 0).unwrap().payload),
        object_lists(&theirs.chunk(0x08, 0).unwrap().payload),
        "the tile sectors' object lists"
    );
    assert_eq!(deposit_values(&ours), deposit_values(&theirs));
    // And it loads back.
    let (back, _) = env.load(&written);
    assert_eq!(back.rts.objects, main.rts.objects);
}
