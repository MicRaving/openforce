// SPDX-License-Identifier: GPL-3.0-or-later
//! MP-01, the proof on real maps: the same map, the same seed and the same command list run twice
//! (and once more on another thread after another world was built and dropped there), and the
//! world hash agrees at every 16th tick for at least 6,000 ticks - on a free-game map with
//! computer players, and on a campaign map with its shipped scripts. A negative control shows that
//! one flipped bit in one figure is caught and attributed. Skips when the install or the corpus is
//! absent. The report names the first divergence (tick and subsystem) when there is one.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sf_ai::{Difficulty, SeatSetup, Skirmish};
use sf_game::footprint::FootprintCatalog;
use sf_game::sync::{Subsystem, SyncHasher, SyncReport};
use sf_game::{AvatarChoice, Cell, Command, GridPlanner, MapGrid, StarterKit, World};
use sf_scriptapi::ScriptApi;

const TICKS: u64 = 6_400;
const EVERY: u64 = 16;

/// One sample: the world's report and a digest of the state that lives beside the world (the
/// computer seats; the script machines).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Sample {
    tick: u64,
    world: SyncReport,
    beside: u64,
}

/// The first difference of two runs, as a message.
fn first_divergence(a: &[Sample], b: &[Sample]) -> Option<String> {
    if a.len() != b.len() {
        return Some(format!("{} samples against {}", a.len(), b.len()));
    }
    for (x, y) in a.iter().zip(b) {
        if x.world != y.world || x.beside != y.beside {
            let mut parts: Vec<&str> = x
                .world
                .differing(&y.world)
                .iter()
                .map(|s| s.name())
                .collect();
            if x.beside != y.beside {
                parts.push("beside-the-world (seats / scripts)");
            }
            return Some(format!("tick {}: {}", x.tick, parts.join(", ")));
        }
    }
    None
}

fn read_vfs(install: &Path) -> sf_io::vfs::Vfs {
    let mut vfs = sf_io::vfs::Vfs::new();
    let mut paks: Vec<_> = std::fs::read_dir(install.join("pak"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
        .collect();
    sf_io::pak::sort_mount_order(&mut paks);
    for pak in &paks {
        vfs.add_pak("", pak).unwrap();
    }
    vfs
}

fn seats_of(doc: &sf_map::MapDocument) -> Vec<Cell> {
    doc.views
        .lightmap
        .as_ref()
        .and_then(|l| l.markers.as_ref())
        .and_then(|m| m.groups.first())
        .map(|g| g.iter().map(|k| Cell::new(k.x, k.y)).collect())
        .unwrap_or_default()
}

/// A free game as the app builds one, headless: the map, the first seat the player's (a fixed
/// command list drives its avatar), the next two computer players.
struct FreeGame {
    world: World,
    ai: Skirmish,
    avatar: u16,
    home: Cell,
    monument: Option<u16>,
    hash_time: Duration,
    hashes: u32,
}

impl FreeGame {
    fn start(map: &str, seed: u64) -> Option<FreeGame> {
        let install = common::install_root()?;
        let map = common::corpus_map(map)?;
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
        let doc = sf_map::MapDocument::load(&map).ok()?;
        let footprints = Arc::new(FootprintCatalog::from_database(&db));
        let grid = MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
        let units = Arc::new(sf_game::UnitCatalog::from_database(&db));
        let mut world = World::new(grid, common::job_table(&install));
        world.place_campaign_objects(&doc);
        world.loot.catalog = Some(sf_game::LootCatalog::from_database(&db));
        world.units = Some(units.clone());
        world.xp.catalog = Some(Arc::new(sf_game::experience::XpCatalog::from_database(&db)));
        world
            .trade
            .install(Arc::new(sf_game::TradeCatalog::from_database(&db)));
        world.heroes.catalog = Some(Arc::new(sf_game::heroes::HeroCatalog::from_database(&db)));
        world.set_battle_rules(sf_game::BattleRules::from_database(&db));
        world.enable_creature_ai();
        world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&db);
        world.footprints = Some(footprints.clone());
        world.buildings = sf_game::buildings::Buildings::from_map(&doc);
        world.init_rts(
            &doc,
            Some(Arc::new(sf_game::rts::RtsCatalog::from_database(&db))),
            Some(footprints),
        );
        world.populate_from_map(&doc, &units);
        world.set_free_game(true);

        let seats = seats_of(&doc);
        assert!(seats.len() >= 2, "a free-game map has seats");
        // The multiplayer heroes of the install: sheet, kit and six-race plan board.
        let vfs = read_vfs(&install);
        let mut heroes = Vec::new();
        for n in 1..=10 {
            let rel = format!("figure_template/predefined/pdm_{n:02}.des");
            let Some(doc) = vfs
                .read_virtual(&rel)
                .ok()
                .and_then(|b| sf_assets::DesDocument::parse(&b).ok())
            else {
                continue;
            };
            if let Some(choice) = AvatarChoice::from_template(&doc) {
                heroes.push((
                    choice,
                    StarterKit::from_des(&doc),
                    sf_game::rts::PlanKit::from_des(&doc),
                ));
            }
        }
        assert!(!heroes.is_empty(), "multiplayer hero templates");

        let mut ai = Skirmish::new(seed);
        let mut avatar_slot = 0;
        let mut human_home = Cell::default();
        for (n, cell) in seats.iter().take(3).enumerate() {
            let owner = u16::try_from(n + 1).unwrap();
            let at = world
                .free_standing_near(*cell, 0, world.rules.bind_search_radius)
                .unwrap_or(*cell);
            let (choice, kit, plans) = &heroes[n % heroes.len()];
            let mut avatar = units.build_avatar(choice, kit, at);
            avatar.owner = owner;
            avatar.cell = at;
            avatar.destination = at;
            let slot = world.free_slot().unwrap();
            world.insert(slot, avatar);
            world.start_idle(slot);
            world.apply_plan_kit(owner, plans);
            world.start_rune_board(owner, &kit.runeboard);
            if n == 0 {
                avatar_slot = slot;
                human_home = *cell;
                continue;
            }
            let race = sf_ai::home_race(&world, *cell).unwrap_or(1);
            world.add_computer_seat(owner, race, *cell, 1);
            let others: Vec<Cell> = seats.iter().copied().filter(|s| s != cell).collect();
            ai.add_seat(
                &world,
                SeatSetup {
                    owner,
                    race,
                    home: *cell,
                    difficulty: Difficulty::Hard,
                    control_avatar: true,
                },
                others,
            );
        }
        ai.start(&mut world);
        let monument = world
            .rts
            .monuments
            .iter()
            .min_by_key(|(_, m)| {
                (
                    sf_game::buildings::engine_distance(m.cell, human_home),
                    m.cell,
                )
            })
            .map(|(id, _)| *id);
        Some(FreeGame {
            world,
            ai,
            avatar: avatar_slot,
            home: human_home,
            monument,
            hash_time: Duration::ZERO,
            hashes: 0,
        })
    }

    /// The human seat's command list: a pure function of the tick.
    fn commands(&self, tick: u64) -> Vec<Command> {
        let ring = |k: u64| {
            let d = [(8i32, 0i32), (0, 8), (-8, 0), (0, -8), (12, 12), (-12, 12)][(k % 6) as usize];
            Cell::new(
                u16::try_from((i32::from(self.home.x) + d.0).max(2)).unwrap(),
                u16::try_from((i32::from(self.home.y) + d.1).max(2)).unwrap(),
            )
        };
        let mut out = Vec::new();
        if tick == 150 {
            if let Some(m) = self.monument {
                out.push(Command::ClaimMonument {
                    player: 1,
                    object: m,
                });
            }
        }
        if tick > 0 && tick % 400 == 40 {
            out.push(Command::Walk {
                figure: self.avatar,
                to: ring(tick / 400),
                run: tick % 800 == 40,
            });
        }
        out
    }

    fn beside(&self) -> u64 {
        let mut h = SyncHasher::new();
        for seat in &self.ai.seats {
            h.debug(&(
                &seat.setup,
                &seat.brain,
                &seat.memory,
                &seat.sight,
                &seat.stats,
            ));
        }
        h.finish()
    }

    fn run(&mut self, ticks: u64) -> Vec<Sample> {
        let mut out = Vec::new();
        for _ in 0..ticks {
            for c in self.commands(self.world.tick) {
                let _ = c.apply(&mut self.world);
            }
            self.ai.before_tick(&mut self.world);
            self.world.step(&mut GridPlanner);
            if self.world.tick.is_multiple_of(EVERY) {
                let t = Instant::now();
                let world = self.world.sync_report();
                self.hash_time += t.elapsed();
                self.hashes += 1;
                out.push(Sample {
                    tick: self.world.tick,
                    world,
                    beside: self.beside(),
                });
            }
        }
        out
    }
}

const FREE_MAP: &str = "map/lan/High_Frontier.map";

#[test]
fn a_free_game_with_computer_players_replays_bit_for_bit() {
    let Some(mut a) = FreeGame::start(FREE_MAP, 7) else {
        println!("skip: install or corpus absent");
        return;
    };
    let mut b = FreeGame::start(FREE_MAP, 7).unwrap();
    let ra = a.run(TICKS);
    let rb = b.run(TICKS);
    assert!(ra.len() as u64 >= TICKS / EVERY);
    assert_eq!(first_divergence(&ra, &rb), None);
    // The run did something: figures moved, stock changed, the hash moved.
    assert_ne!(ra[0].world.total(), ra[ra.len() - 1].world.total());
    assert_ne!(
        ra[0].world.part(Subsystem::Figures),
        ra[ra.len() - 1].world.part(Subsystem::Figures)
    );
    assert_ne!(
        ra[0].world.part(Subsystem::Rts),
        ra[ra.len() - 1].world.part(Subsystem::Rts)
    );
    let live = a.world.figures().filter(|(_, f)| !f.is_free()).count();
    eprintln!(
        "free game {FREE_MAP}: {TICKS} ticks, {} samples, {live} live figures, grid {}x{}; \
         sync_report {:?} on average",
        ra.len(),
        a.world.grid.size(),
        a.world.grid.size(),
        a.hash_time / a.hashes.max(1)
    );
    // A different seed is a different game (the hash is not blind).
    let mut c = FreeGame::start(FREE_MAP, 8).unwrap();
    let rc = c.run(800);
    assert!(first_divergence(&ra[..rc.len()], &rc).is_some());
}

#[test]
fn a_free_game_on_another_thread_after_another_world_replays_the_same() {
    let Some(mut main) = FreeGame::start(FREE_MAP, 11) else {
        println!("skip: install or corpus absent");
        return;
    };
    let reference = main.run(TICKS);
    let handle = std::thread::Builder::new()
        .name("sync-other".into())
        .stack_size(16 << 20)
        .spawn(move || {
            // A different allocation history: another map's world is built, stepped and
            // dropped first, then junk of odd sizes, then the real run.
            if let Some(mut other) = FreeGame::start("map/lan/Ashvale.map", 3) {
                other.run(300);
            }
            let junk: Vec<Vec<u8>> = (0..400).map(|i| vec![i as u8; 1013 + 7 * i]).collect();
            let mut run = FreeGame::start(FREE_MAP, 11).unwrap();
            let out = run.run(TICKS);
            drop(junk);
            out
        })
        .unwrap();
    let other = handle.join().unwrap();
    assert_eq!(first_divergence(&reference, &other), None);
}

/// One bit of one figure on a real map: caught, and named as the figure table.
#[test]
fn a_flipped_bit_on_a_real_map_is_caught_and_attributed() {
    let Some(mut a) = FreeGame::start(FREE_MAP, 5) else {
        println!("skip: install or corpus absent");
        return;
    };
    let mut b = FreeGame::start(FREE_MAP, 5).unwrap();
    a.run(400);
    b.run(400);
    assert_eq!(a.world.sync_report(), b.world.sync_report());
    let victim = b
        .world
        .figures()
        .find(|(_, f)| !f.is_free() && f.owner == 0)
        .map(|(i, _)| i)
        .expect("a neutral figure");
    b.world.figure_mut(victim).unwrap().stats.life.base ^= 1;
    let (x, y) = (a.world.sync_report(), b.world.sync_report());
    assert_ne!(x.total(), y.total());
    assert_eq!(x.differing(&y), vec![Subsystem::Figures]);
    // And it persists: a bit that is never put back stays a divergence 160 ticks on.
    let after_a = a.run(160);
    let after_b = b.run(160);
    assert!(first_divergence(&after_a, &after_b).is_some());
}

// ---------------------------------------------------------------------------------------------
// The campaign map with its shipped scripts.

struct Campaign {
    world: World,
    api: ScriptApi,
    avatar: u16,
    home: Cell,
}

impl Campaign {
    /// Greyfell as a new game starts it (the script host armed, the avatar by the start monument).
    fn start() -> Option<Campaign> {
        let install = common::install_root()?;
        let grid = common::greyfell_grid(&install)?;
        let doc = sf_map::MapDocument::load(&common::corpus_map("map/campaign/000_Greyfell.map")?)
            .ok()?;
        let units = common::unit_catalog(&install)?;
        let mut world = World::new(grid, common::job_table(&install));
        world.set_battle_rules(common::battle_rules(&install)?);
        world.buildings = sf_game::buildings::Buildings::from_map(&doc);
        world.populate_from_map(&doc, &units);
        let at = sf_game::campaign_start_cell(&doc, world.grid.size())?;
        let mut hero = units.build_avatar(&AvatarChoice::default(), &StarterKit::default(), at);
        hero.cell = at;
        hero.destination = at;
        let avatar = world.free_slot()?;
        world.insert(avatar, hero);
        world.start_idle(avatar);
        world.units = Some(units);
        let api = ScriptApi::new(&install, 63).expect("script host");
        Some(Campaign {
            world,
            api,
            avatar,
            home: at,
        })
    }

    fn commands(&self, tick: u64) -> Vec<Command> {
        // After the opening cutscene (1310) the player walks the avatar about; each leg is a
        // pure function of the tick.
        if tick >= 1400 && tick % 300 == 100 {
            let k = (tick / 300) as i32;
            let d = [(6, 2), (-4, 8), (10, -3), (-9, -6), (3, 12)][(k % 5) as usize];
            return vec![Command::Walk {
                figure: self.avatar,
                to: Cell::new(
                    u16::try_from((i32::from(self.home.x) + d.0).max(2)).unwrap(),
                    u16::try_from((i32::from(self.home.y) + d.1).max(2)).unwrap(),
                ),
                run: k % 2 == 0,
            }];
        }
        Vec::new()
    }

    fn scripts(&self) -> u64 {
        let mut h = SyncHasher::new();
        match self.api.export_chunks() {
            Ok(chunks) => h.debug(&chunks),
            Err(e) => h.debug(&format!("{e:?}")),
        }
        h.finish()
    }

    fn run(&mut self, ticks: u64) -> Vec<Sample> {
        let mut out = Vec::new();
        for _ in 0..ticks {
            for c in self.commands(self.world.tick) {
                let _ = c.apply(&mut self.world);
            }
            self.world.step(&mut GridPlanner);
            self.api.pump(&mut self.world);
            self.api.take_cutscene_events();
            self.api.take_dialog();
            if self.world.tick.is_multiple_of(EVERY) {
                out.push(Sample {
                    tick: self.world.tick,
                    world: self.world.sync_report(),
                    beside: self.scripts(),
                });
            }
        }
        out
    }
}

#[test]
fn a_campaign_map_with_its_scripts_replays_bit_for_bit() {
    let Some(mut a) = Campaign::start() else {
        println!("skip: install or corpus absent");
        return;
    };
    let mut b = Campaign::start().unwrap();
    let ra = a.run(TICKS);
    let rb = b.run(TICKS);
    assert!(ra.len() as u64 >= TICKS / EVERY);
    assert_eq!(first_divergence(&ra, &rb), None);
    assert_ne!(ra[0].world.total(), ra[ra.len() - 1].world.total());
    // The scripts ran: their state moved, too.
    assert_ne!(ra[0].beside, ra[ra.len() - 1].beside);
    eprintln!(
        "campaign Greyfell: {TICKS} ticks, {} samples, script state {:016x} .. {:016x}",
        ra.len(),
        ra[0].beside,
        ra[ra.len() - 1].beside
    );
}

#[test]
fn a_campaign_map_on_another_thread_after_another_world_replays_the_same() {
    let Some(mut main) = Campaign::start() else {
        println!("skip: install or corpus absent");
        return;
    };
    let reference = main.run(TICKS);
    let handle = std::thread::Builder::new()
        .name("sync-other-campaign".into())
        .stack_size(16 << 20)
        .spawn(move || {
            if let Some(mut other) = FreeGame::start("map/lan/The_Pit.map", 1) {
                other.run(200);
            }
            let junk: Vec<Vec<u8>> = (0..300).map(|i| vec![i as u8; 2003 + 3 * i]).collect();
            let mut run = Campaign::start().unwrap();
            let out = run.run(TICKS);
            drop(junk);
            out
        })
        .unwrap();
    assert_eq!(first_divergence(&reference, &handle.join().unwrap()), None);
}
