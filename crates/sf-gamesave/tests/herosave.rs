// SPDX-License-Identifier: GPL-3.0-or-later
//! Rune heroes in saves (HERO-01-10): the rune board, the hero records and the hero slots load
//! from retail saves, an unchanged world writes the source bytes, and a hero summoned in
//! OpenForce survives a save and a reload (mid-summoning and out in the world).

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
use sf_game::heroes::{BoardSlot, HeroCatalog, KIND_HERO};
use sf_game::rts::{ProductionItem, RtsCatalog};
use sf_game::{GridPlanner, JobTable, MapGrid, World};
use sf_gamesave::{herosave, load, LoadContext, SaveSession};

const MAIN: &str = r"D:\spellforce_reconstruction\Rust";

fn env_or(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

fn install() -> PathBuf {
    env_or(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    )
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
    let install = install();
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
fn the_campaign_save_holds_five_heroes_on_its_board() {
    let path = install().join("save/campaign3/MicRaving~AUTOSAVE.sav");
    let Ok(save) = sf_save::SaveFile::load(&path) else {
        println!("skip: {} absent", path.display());
        return;
    };
    let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let carry = herosave::read(&save, &mut world);
    assert!(carry.is_active());
    let board = world.heroes.board(1);
    assert_eq!(board.heroes, [4756, 4717, 4788, 4635, 4727]);
    // The save's slots 2..=7 hold human, dwarf, elf, dark elf, orc, troll; the places run human,
    // dwarf, elf, orc, troll, dark elf (pages 0x12..=0x17), so the last three swap.
    assert_eq!(board.workers, [4334, 4314, 4322, 4342, 4352, 4293]);
    let r = &world.heroes.records[&(1, 0)];
    assert_eq!((r.creo, r.level, r.head, r.flags), (2195, 29, 4, 1));
    assert_eq!(r.name, "Hexe Nuala");
    assert_eq!(world.heroes.records.len(), 5);
    // Every record equals what the data makes of its board item but the name, which the save
    // holds in the language it was played in (German).
    if let Ok(db) = sf_data::Database::load(&install().join("data").join("GameData.cff")) {
        let c = HeroCatalog::from_database(&db);
        for (slot, item) in board.heroes.iter().enumerate() {
            let mut from_data = c.record_for(*item).unwrap();
            let saved = &world.heroes.records[&(1, slot as u8)];
            from_data.name.clone_from(&saved.name);
            assert_eq!(&from_data, saved, "slot {slot}");
        }
    }
    // The characters' worn items: the five heroes wear what the player gave them.
    assert!(world.heroes.equipment.contains_key(&(1, 1)));
    assert!(herosave::db_edits(&save, &carry, &world)
        .unwrap()
        .is_empty());
}

/// SAVE-01-80: six worker runes placed in OpenForce are written into the engine's page slots -
/// the dark elves' page `0x17` in slot 5, the orcs' and trolls' in 6 and 7 - and come back in
/// their places; the character save built from that file names each by its page.
#[test]
fn six_worker_runes_save_into_the_engines_slots_and_reload() {
    let (Some(env), Some(bytes)) = (env(), t001("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    let mut board = world.heroes.board(1);
    // Human, dwarf, elf, orc, troll, dark elf: the board items of `MicRaving~AUTOSAVE`.
    let workers = [4334, 4314, 4322, 4342, 4352, 4293];
    for (place, item) in workers.iter().enumerate() {
        let race = env.heroes.items[item].race;
        assert_eq!(
            sf_game::heroes::worker_slot_of_rune_race(race),
            Some(place),
            "item {item} of rune race {race}"
        );
    }
    board.workers = workers;
    world.heroes.boards.insert(1, board);

    let written = session.save(&world).unwrap();
    let (back, again) = env.load(&written);
    assert_eq!(back.heroes.board(1), board);
    assert_eq!(
        again.save(&back).unwrap(),
        written,
        "a second save is equal"
    );
    let file = sf_save::SaveFile::parse(&written).unwrap();
    let db = file.dump("DB.sav").unwrap();
    let held: Vec<u16> = (2..=7u16)
        .map(|slot| {
            let rows = &db.chunk(herosave::BOARD_CHUNK, slot).unwrap().payload;
            sf_gamesave::lootsave::decode_rows(rows).unwrap()[0].item
        })
        .collect();
    assert_eq!(held, [4334, 4314, 4322, 4293, 4342, 4352]);

    let avatar = world.avatar().unwrap();
    let file =
        sf_gamesave::charbook::character_save(&written, &world, avatar, "SIX", r"C:\six.sav", 1)
            .unwrap();
    let char_save = sf_save::SaveFile::parse(&file).unwrap();
    let kinds: Vec<(u8, u16)> = char_save
        .char_save()
        .unwrap()
        .items
        .iter()
        .filter(|r| (0x12..=0x17).contains(&r.bytes[0]))
        .filter_map(|r| r.item_id().map(|i| (r.bytes[0], i)))
        .collect();
    let want: Vec<(u8, u16)> = (0x12u8..)
        .zip(workers)
        .map(|(kind, item)| (kind, env.heroes.rune_of(item).unwrap()))
        .collect();
    assert_eq!(kinds, want);
}

/// SAVE-01-80 in the shipped files: every worker rune of every retail map and character save
/// stands on its own race's page.
#[test]
fn every_retail_worker_rune_stands_on_its_races_page() {
    let Ok(db) = sf_data::Database::load(&install().join("data").join("GameData.cff")) else {
        println!("skip: no install");
        return;
    };
    let catalog = HeroCatalog::from_database(&db);
    let mut seen = [0usize; 6];
    let mut check = |page: u8, item: u16, what: &Path| {
        let Some(rune) = catalog.items.get(&item) else {
            return;
        };
        let place = usize::from(page - 0x12);
        assert_eq!(
            sf_game::heroes::worker_slot_of_rune_race(rune.race),
            Some(place),
            "{}: item {item} on page {page:#x}",
            what.display()
        );
        seen[place] += 1;
    };
    let mut stack = vec![install().join("save")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let Ok(file) = sf_save::SaveFile::load(&path) else {
                continue;
            };
            if let Some(char_save) = file.char_save() {
                for r in &char_save.items {
                    if (0x12..=0x17).contains(&r.bytes[0]) {
                        if let Some(item) = r.item_id() {
                            check(r.bytes[0], item, &path);
                        }
                    }
                }
            } else if let Ok(db) = file.dump("DB.sav") {
                for (slot, page) in herosave::BOARD_PAGES.into_iter().skip(1) {
                    let Some(c) = db.chunk(herosave::BOARD_CHUNK, slot) else {
                        continue;
                    };
                    for r in sf_gamesave::lootsave::decode_rows(&c.payload).unwrap() {
                        check(page, r.item, &path);
                    }
                }
            }
        }
    }
    println!("worker runes by place: {seen:?}");
}

#[test]
fn a_hero_summoned_in_greyfell_survives_save_and_reload() {
    let (Some(env), Some(bytes)) = (env(), t001("Grarg~000_Greyfell.sav")) else {
        println!("skip: install, corpus or the T-001 save absent");
        return;
    };
    let (mut world, session) = env.load(&bytes);
    assert_eq!(
        world.heroes.board(1).workers[0],
        796,
        "the human worker rune"
    );
    assert_eq!(
        session.save(&world).unwrap(),
        bytes,
        "unchanged: the source"
    );

    // A rune of Warrior Cord in the rune page, onto the board, summoned at the claimed
    // monument.
    let monument = *world
        .rts
        .monuments
        .iter()
        .find(|(_, m)| m.owner == 1)
        .map(|(k, _)| k)
        .expect("the claimed monument");
    let mut inv = world.loot.inventory(1).cloned().unwrap_or_default();
    inv.put(776, 1, 0x10, |_| 0x10);
    world.loot.set_inventory(1, inv);
    world.place_rune(1, 776, BoardSlot::Hero(0)).unwrap();
    let hero = world.summon_hero(1, monument, 0).unwrap();
    for _ in 0..10 {
        world.step(&mut GridPlanner);
    }

    // Saved while it is summoned: the queue entry comes back as the hero's.
    let mid = session.save(&world).unwrap();
    let (w2, _) = env.load(&mid);
    assert_eq!(w2.heroes.board(1).heroes[0], 836);
    assert_eq!(w2.heroes.records[&(1, 0)].creo, 130);
    assert_eq!(w2.summoned_hero(1, 0), Some(hero));
    let entry = w2.rts.monuments[&monument].queue.front().copied().unwrap();
    assert_eq!(entry.item, ProductionItem::Hero(0));
    assert_eq!(entry.figure, hero);
    assert_eq!(w2.figure(hero).unwrap().job.task, KIND_HERO);
    assert!(
        w2.rts.monuments[&monument].progress > 0,
        "the summoning goes on"
    );

    // Out in the world.
    for _ in 0..150 {
        world.step(&mut GridPlanner);
    }
    let out = world.figure(hero).unwrap().clone();
    assert!(out.cell != sf_game::Cell::default());
    let after = session.save(&world).unwrap();
    let (w3, s3) = env.load(&after);
    assert_eq!(w3.summoned_hero(1, 0), Some(hero));
    let back = w3.figure(hero).unwrap();
    assert_eq!(back.job.task, KIND_HERO);
    assert_eq!(back.cell, out.cell);
    assert_eq!(back.level, 1);
    assert_eq!(w3.heroes.board(1).heroes[0], 836);
    assert_eq!(w3.loot.inventory(1).unwrap().count(776), 0);
    // The player's hero name went into the players' chunk.
    let dump = s3.source().dump(s3.dump_name()).unwrap();
    let players = dump.chunk(0x15, 0).unwrap();
    let units: Vec<u16> = "Warrior Cord".encode_utf16().collect();
    let needle: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    assert!(
        players.payload.windows(needle.len()).any(|w| w == needle),
        "the hero's name in 0x15"
    );
    // And a reloaded unchanged world writes the same bytes again.
    assert_eq!(s3.save(&w3).unwrap(), after);
}
