// SPDX-License-Identifier: GPL-3.0-or-later
//! A race's AI profile changes a free-game seat (AI-02-40/-41/-42, AI-PLAN package 8; the owner's
//! decisions D1-D7 of 2026-11-29), measured on a shipped map for thirty game minutes.
//!
//! The same match is played twice from the same seed on Coop_08_light: once with the Automatic
//! profile (the game before profiles existed) and once with a profile that puts a building first,
//! prefers a unit, delays the first raid by the schema's maximum, keeps two more figures at home
//! and fortifies the base. The numbers the assertions name are the report's.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::sync::Arc;

use sf_ai::{AiProfile, ArmyWeight, Defence, Difficulty, SeatSetup, Skirmish};
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::{RtsCatalog, RtsState};
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, BattleRules, Cell, JobTable, MapGrid, StarterKit, World};

/// The playtester's human start on Coop_08_light (the map's own seat list).
const HUMAN_SEAT: Cell = Cell::new(269, 245);
/// The elf seat's cell (its bindstone, object 1462).
const ELF_SEAT: Cell = Cell::new(262, 262);
/// Half an hour of game ticks (ten a second).
const TICKS: u32 = 18_000;

fn install_root() -> Option<PathBuf> {
    let path = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard")
        });
    path.join("pak").is_dir().then_some(path)
}

fn corpus_map(relative: &str) -> Option<PathBuf> {
    let root = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked"));
    let p = root.join(relative);
    p.is_file().then_some(p)
}

fn vfs_of(install: &std::path::Path) -> Option<sf_io::vfs::Vfs> {
    let mut vfs = sf_io::vfs::Vfs::new();
    let mut paks: Vec<PathBuf> = std::fs::read_dir(install.join("pak"))
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
        .collect();
    sf_io::pak::sort_mount_order(&mut paks);
    for pak in &paks {
        vfs.add_pak("", pak).ok()?;
    }
    Some(vfs)
}

fn job_table(install: &std::path::Path) -> JobTable {
    let vfs = vfs_of(install).expect("the install's paks");
    let bytes = vfs.read_virtual("data/jobdata.des").expect("JobData.des");
    JobTable::from_des(&sf_assets::DesDocument::parse(&bytes).unwrap()).unwrap()
}

fn hero(vfs: &sf_io::vfs::Vfs, stem: &str) -> Option<(AvatarChoice, StarterKit)> {
    let bytes = vfs
        .read_virtual(&format!("figure_template/predefined/{stem}.des"))
        .or_else(|_| vfs.read_virtual(&format!("figure_templates/predefined/{stem}.des")))
        .ok()?;
    let doc = sf_assets::DesDocument::parse(&bytes).ok()?;
    Some((
        AvatarChoice::from_template(&doc)?,
        StarterKit::from_des(&doc),
    ))
}

/// Coop_08_light as a free game builds it (the same loader the app's own test uses): the human's
/// ready-made avatar (owner 1) on its seat and the elf seat (owner 2, race 3, `pdm_02p`) with its
/// multiplayer plan board, at `difficulty`.
fn coop08(difficulty: Difficulty) -> Option<(World, Skirmish)> {
    let install = install_root()?;
    let map = corpus_map("map/lanfreegame/Coop_08_light.map")?;
    let vfs = vfs_of(&install)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let units = Arc::new(UnitCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&map).ok()?;
    let feet = Arc::new(FootprintCatalog::from_database(&db));
    let mut world = World::new(
        MapGrid::from_map_with(&doc, Some(&feet)).ok()?,
        job_table(&install),
    );
    world.set_battle_rules(BattleRules::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    world.rts = RtsState::from_map(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(feet),
        60,
    );
    world.set_free_game(true);
    let mut avatar = |stem: &str, owner: u16, at: Cell| -> Option<u16> {
        let (choice, kit) = hero(&vfs, stem)?;
        let mut f = units.build_avatar(&choice, &kit, at);
        f.owner = owner;
        f.cell = at;
        f.destination = at;
        let slot = world.free_slot()?;
        world.insert(slot, f);
        world.start_idle(slot);
        Some(slot)
    };
    avatar("pdm_01p", 1, HUMAN_SEAT)?;
    avatar("pdm_02p", 2, ELF_SEAT)?;
    let bytes = vfs
        .read_virtual("figure_template/predefined/pdm_02p.des")
        .ok()?;
    let kit = sf_game::rts::PlanKit::from_des(&sf_assets::DesDocument::parse(&bytes).ok()?);
    world.apply_plan_kit(2, &kit);
    world.add_computer_seat(2, 3, ELF_SEAT, difficulty.level());
    let sim = Skirmish::new(1);
    Some((world, sim))
}

fn setup(difficulty: Difficulty) -> SeatSetup {
    SeatSetup {
        owner: 2,
        race: 3,
        home: ELF_SEAT,
        difficulty,
        control_avatar: true,
    }
}

/// What one thirty-minute run left behind.
#[derive(Debug, Default)]
struct Run {
    /// The tick the first wave left (`Brain::last_wave` of the first wave), if one did.
    first_wave: Option<u64>,
    /// The figures in that wave.
    wave_size: usize,
    /// The building kinds the seat placed, with the tick each first appeared.
    first_placed: Option<(u64, u8)>,
    /// The seated army's unit ids at the end, counted.
    units: Vec<(u16, u32)>,
    /// The defence preset the seat resolved.
    defence: Defence,
    /// Where the army rallied.
    rally: Option<Cell>,
    /// Figures and buildings at the end (the referee's standing).
    soldiers: u32,
    buildings: u32,
    /// The seat's own build order, as it stood at the end of the run.
    notes: Vec<(u64, String)>,
}

/// Play one match with `profile` and collect what changed.
fn play(difficulty: Difficulty, profile: AiProfile, preferred_building: u8) -> Option<Run> {
    let (mut world, mut sim) = coop08(difficulty)?;
    sim.add_seat_with_profile(&world, setup(difficulty), profile, vec![HUMAN_SEAT]);
    sim.start(&mut world);
    let mut planner = sf_game::GridPlanner;
    let mut run = Run::default();
    let mut first_placed = None;
    for _ in 0..TICKS {
        sim.before_tick(&mut world);
        world.step(&mut planner);
        if first_placed.is_none() {
            if let Some(record) = world
                .rts
                .records
                .values()
                .find(|r| r.owner == 2 && r.kind == preferred_building)
            {
                first_placed = Some((world.tick, record.kind));
            }
        }
        if run.first_wave.is_none() {
            if let Some(seat) = sim.seat(2) {
                if seat.brain.waves > 0 {
                    run.first_wave = seat.brain.last_wave;
                    run.wave_size = seat.brain.wave.len();
                }
            }
        }
    }
    let seat = sim.seat(2)?;
    run.first_placed = first_placed;
    run.defence = seat.brain.params.defence;
    run.rally = seat.brain.rally;
    run.notes = seat.brain.notes.clone();
    let standing = sf_ai::referee::standing(&world, 2, 3);
    run.soldiers = standing.soldiers;
    run.buildings = standing.buildings;
    let mut counts: std::collections::BTreeMap<u16, u32> = std::collections::BTreeMap::new();
    for (i, f) in world.figures() {
        if f.owner != 2 || world.avatar_of(2) == Some(i) || world.is_worker(i) {
            continue;
        }
        *counts.entry(f.unit_id).or_default() += 1;
    }
    run.units = counts.into_iter().collect();
    Some(run)
}

#[test]
fn a_profile_changes_the_thirty_minute_skirmish() {
    let Some((world, _)) = coop08(Difficulty::Medium) else {
        println!("skip: install or corpus absent");
        return;
    };
    let catalog = world.rts.catalog.clone().expect("the RTS catalog");
    let plans = world.building_plans(2, 3);
    let units = world.unit_plans(2, 3);
    println!("plan kinds {plans:?}\nunit plans {units:?}");
    assert!(!plans.is_empty() && !units.is_empty());
    // The building the profile puts first: building 40 of this fixture's own board (`pdm_02p` on
    // Coop_08_light, above: tier 2, 300 wood) sits in the derived order's second tier behind the
    // second woodcutter and the small headquarters, so the profile can move it to that stage's
    // front and the automatic run builds it later.
    let preferred_building = 40u8;
    assert!(
        plans.contains(&preferred_building),
        "the fixture's board carries {preferred_building}: {plans:?}"
    );
    // The unit the profile prefers: the seat's cheapest field unit (it can pay for it early).
    let preferred_unit = *units
        .iter()
        .min_by_key(|u| {
            catalog
                .army
                .get(u)
                .map(|d| d.cost.iter().map(|(_, n)| u32::from(*n)).sum::<u32>())
                .unwrap_or(u32::MAX)
        })
        .expect("a field unit");
    println!("preferred building {preferred_building}, preferred unit {preferred_unit}");

    let automatic = AiProfile::default();
    let profiled = AiProfile {
        attack_margin_shift: Some(-0.2),
        first_raid_delay: Some(6_000),
        home_crew_shift: Some(2),
        defence: Some(Defence::Fortified),
        build_order: Some(vec![u16::from(preferred_building)]),
        army: Some(vec![ArmyWeight {
            unit: preferred_unit,
            weight: 5,
        }]),
    };
    let a = play(Difficulty::Medium, automatic, preferred_building).expect("the automatic run");
    let b = play(Difficulty::Medium, profiled, preferred_building).expect("the profiled run");
    println!("automatic {a:?}\nprofiled {b:?}");

    // What the profile promises, in the numbers the run shows.
    assert_eq!(
        a.defence,
        Defence::Choke,
        "Medium is Choke points (AI-02-37)"
    );
    assert_eq!(b.defence, Defence::Fortified, "the profile's preset wins");
    // D5: the first raid never before the difficulty's clock plus the profile's delay.
    match (a.first_wave, b.first_wave) {
        (Some(ta), Some(tb)) => assert!(
            tb >= ta + 6_000,
            "the first raid waits 6000 ticks more ({ta} -> {tb})"
        ),
        (Some(ta), None) => assert!(
            ta + 6_000 > u64::from(TICKS),
            "the profiled seat's first raid is later than the automatic one ({ta}) and not \
             inside the thirty minutes"
        ),
        (None, _) => panic!("the automatic seat never sent a wave; the run is no match"),
    }
    // D6: the preferred unit ranks first among the units the seat can pay for, so the seat fields
    // more of it than the Automatic taste did.
    let count = |run: &Run, unit: u16| {
        run.units
            .iter()
            .find(|(id, _)| *id == unit)
            .map_or(0, |(_, n)| *n)
    };
    assert!(
        count(&b, preferred_unit) > count(&a, preferred_unit),
        "the profile's preferred unit {preferred_unit} is fielded more: automatic {:?}, \
         profiled {:?}",
        a.units,
        b.units
    );
    // The explicit build order moves the building to the front of its own stage (AI-02-42): the
    // seat's own "order" note names the steps in stage order, so building 40 stands before the
    // stage's other steps in the profiled run and behind them in the automatic one.
    let order_line = |run: &Run| -> String {
        run.notes
            .iter()
            .find(|(_, text)| text.starts_with("order "))
            .map(|(_, text)| text.clone())
            .unwrap_or_default()
    };
    let step = format!("{preferred_building}x1s5");
    let position = |line: &str, needle: &str| line.split_whitespace().position(|s| s == needle);
    let (a_order, b_order) = (order_line(&a), order_line(&b));
    println!("automatic order: {a_order}\nprofiled order: {b_order}");
    let a_pos = position(&a_order, &step);
    let b_pos = position(&b_order, &step);
    let a_anchor = position(&a_order, "26x1s5");
    let b_anchor = position(&b_order, "26x1s5");
    assert_eq!(
        (a_pos.is_some(), b_pos.is_some()),
        (true, true),
        "both orders name {step}"
    );
    assert!(
        b_pos < b_anchor && a_pos > a_anchor,
        "the profile puts {step} before the stage's small headquarters: automatic {a_order}, \
         profiled {b_order}"
    );
    // And the placed building bears it out: the profiled seat places 40 earlier than the
    // automatic one (which builds the stage's other steps first).
    let (ta, tb) = match (a.first_placed, b.first_placed) {
        (Some((ta, _)), Some((tb, _))) => (ta, tb),
        other => panic!("both seats place building {preferred_building}: {other:?}"),
    };
    assert!(
        tb < ta,
        "the profiled seat places {preferred_building} at {tb}, the automatic one at {ta}"
    );
    // Both seats played a match (a wave and soldiers), not a stalled economy.
    assert!(
        a.soldiers > 0 && b.soldiers > 0,
        "both seats field soldiers: {} / {}",
        a.soldiers,
        b.soldiers
    );
}
