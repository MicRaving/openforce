// SPDX-License-Identifier: GPL-3.0-or-later
//! The sample mod (`assets/mods/sample-nightfall-spells`) through the game's own load path: a
//! mount root whose `mods.json` names the repository's sample folder, the `sfmod.json` script
//! entry a platform load runs, and the merged `GameData.cff` the world reads its rows from.
//!
//! One test per spell of the sample, one for the orb enchant proc, one for the data rows and one
//! for the two buildings the SFSF building JSON turns into rows and outlines. Skips without an
//! install; the corpus map is not needed (the grid is flat), so the tests run on a shard.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use sf_game::footprint::FootprintCatalog;
use sf_game::rts::monument::Monument;
use sf_game::spells::Blow;
use sf_game::spells::{SpellCatalog, SpellTarget};
use sf_game::{Cell, Figure, JobTable, MapGrid, World};
use sf_scriptapi::ScriptApi;

/// The install the corpus rule reads.
fn install() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL")?);
    dir.join("data")
        .join("GameData.cff")
        .is_file()
        .then_some(dir)
}

/// The sample mod as this repository ships it.
fn sample_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/mods/sample-nightfall-spells")
}

fn scratch(name: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let root = target.join("modsample14").join(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("the scratch mount root");
    root
}

/// A loaded sample: the mod set (the real plan, merge and script list), the script host that ran
/// `sfmod.json`'s entry, and a world whose spell catalogue is the merged database.
struct Loaded {
    set: sf_mod::ModSet,
    install: PathBuf,
    api: ScriptApi,
    world: World,
}

fn load(tag: &str) -> Option<Loaded> {
    let install = install()?;
    let root = scratch(tag);
    let sample = sample_dir();
    assert!(
        sample.join("sfmod.json").is_file(),
        "the sample mod is in the repository: {}",
        sample.display()
    );
    let list = serde_json::json!({
        "mods": [ { "id": "sample-nightfall-spells", "path": sample.to_string_lossy() } ]
    });
    std::fs::write(root.join("mods.json"), list.to_string()).unwrap();
    let set = sf_mod::ModSet::resolve(&root);
    assert_eq!(
        set.ids(),
        ["sample-nightfall-spells"],
        "the plan: {:?}",
        set.notes()
    );
    let cff = install.join("data").join("GameData.cff");
    let db = set
        .load_database(&cff)
        .expect("the sample's rows merge over the install's database");
    let mut api = ScriptApi::new_mounted(
        &install,
        &|vfs| {
            assert!(set.mount_scripts(vfs).is_empty());
        },
        None,
        63,
    )
    .expect("a script host over the install");
    // What the platform load does: the manifest's entries, minus a key the install serves itself
    // (a shadowed copy already runs at the load; running it twice would register twice).
    let scripts: Vec<String> = set
        .event_scripts(63)
        .into_iter()
        .filter(|key| !api.base_script_exists(key))
        .collect();
    assert_eq!(scripts, vec!["script/mod/nightfall.lua"]);
    api.set_event_scripts(scripts);
    api.load_with(&[], &[]);
    let mut world = World::new(MapGrid::flat(512), JobTable::from_millis(&[]));
    world.handlers.spells = SpellCatalog::from_database(&db);
    world.xp.catalog = Some(std::sync::Arc::new(
        sf_game::experience::XpCatalog::from_database(&db),
    ));
    // The first pump adopts the registrations the entry script made (the mod jobs and the
    // before handlers) and draws the world.
    api.pump(&mut world);
    Some(Loaded {
        set,
        install,
        api,
        world,
    })
}

/// The handler errors that name the sample (a base script's own complaint is not ours).
fn assert_no_sample_errors(l: &Loaded) {
    let bad: Vec<_> = l
        .api
        .errors()
        .into_iter()
        .filter(|(file, _)| file.contains("nightfall"))
        .collect();
    assert!(bad.is_empty(), "the sample's script failed: {bad:?}");
    // A job handler's failure is a console line, not a file error: the SFSF hook names the mod.
    let reported: Vec<String> = l
        .api
        .log()
        .into_iter()
        .filter(|line| {
            line.contains("nightfall.lua") || line.contains("SFSF sample-nightfall-spells")
        })
        .collect();
    assert!(
        reported.is_empty(),
        "the sample reported faults: {reported:?}"
    );
}

fn unit(owner: u16, cell: Cell) -> Figure {
    let mut f = Figure {
        cell,
        destination: cell,
        owner,
        unit_id: 100,
        race: 1,
        level: 1,
        ..Figure::default()
    };
    f.stats.life.base = 100;
    f.stats.mana.base = 1000;
    f
}

fn life_of(world: &World, figure: u16) -> u32 {
    world
        .figure(figure)
        .map(|f| u32::from(f.stats.life.max().saturating_sub(f.stats.life.used)))
        .unwrap_or(0)
}

fn mana_used(world: &World, figure: u16) -> u32 {
    world
        .figure(figure)
        .map_or(0, |f| u32::from(f.stats.mana.used))
}

/// Steps the spell table `ticks` times with the step world set (the way `World::step` holds it),
/// then pumps so the queued writes land.
fn step_and_pump(l: &mut Loaded, ticks: u32) {
    {
        let _guard = sf_game::script_events::set_step_world(&l.world);
        for _ in 0..ticks {
            l.world.tick += 1;
            l.world.step_spells();
        }
    }
    l.api.pump(&mut l.world);
}

/// A direct `figure.melee_hit` emission (the before chain), as `melee_swing` drives it.
fn melee_hit(l: &mut Loaded, attacker: u16, target: u16, damage: u16) -> u16 {
    let _guard = sf_game::script_events::set_step_world(&l.world);
    l.world
        .handlers
        .script
        .melee_hit(attacker, target, damage, false)
}

#[test]
fn the_sample_ships_the_rows_its_manifest_claims() {
    let Some(l) = load("rows") else {
        return;
    };
    let spells = &l.world.handlers.spells;
    let row = |id: u16| spells.row(id).unwrap_or_else(|| panic!("row {id}"));
    assert_eq!(
        (row(9001).line, row(9001).mana, row(9001).cast_ms),
        (243, 10, 500)
    );
    assert_eq!((row(9001).params[0], row(9001).params[1]), (30_000, 50));
    assert_eq!(row(9002).line, 244);
    assert_eq!(row(9002).params[..2], [20, 9007]);
    assert_eq!(row(9003).line, 245);
    assert_eq!(row(9003).params[..2], [20, 8]);
    assert_eq!(row(9004).line, 246);
    assert_eq!(row(9004).params[..3], [250, 1000, 3]);
    // The orbs' bodies are the engine's own jobs, borrowed by the mod's own lines (job 14 Pain,
    // job 51 Thorns; SPELL-01-37), with the mod's rows carrying the progression.
    assert_eq!(row(9005).line, 247);
    assert_eq!(row(9006).line, 248);
    assert_eq!(row(9007).line, 249);
    assert_eq!(
        sf_game::spells::spell_job(247),
        0,
        "line 247 is not in the exe's switch"
    );
    let job = |line: u16| {
        l.world
            .handlers
            .mod_spells
            .job_of(line, sf_game::spells::spell_job(line))
    };
    assert_eq!(job(247), 14, "Orb of Pain runs the Pain body");
    assert_eq!(job(248), 51, "Orb of Thorns runs the Thorns body");
    assert_eq!(job(249), 14, "Thorn Burst runs the Pain body");
    // getLeveledSpellID (0x0066DE20) over the mod's own line: the row the level meets.
    assert_eq!(l.world.best_spell_of_line(9005, 1), Some(9005));
    assert_eq!(l.world.best_spell_of_line(9005, 7), Some(9015));
    assert_eq!(l.world.best_spell_of_line(9005, 10), Some(9016));
    assert_eq!(l.world.best_spell_of_line(9006, 9), Some(9006));
    assert_eq!(l.world.best_spell_of_line(9006, 10), Some(9017));
    // The seven own lines arrived with the rows above (2054), and line 242 is untouched.
    for line in [243u16, 244, 245, 246, 247, 248, 249] {
        assert!(spells.line(line).is_some(), "line {line} is in the table");
    }
    assert_eq!(
        spells.line(242).map(|l| l.text_id),
        Some(0),
        "the shipped placeholder line keeps its own row"
    );
    // Nothing in the sample's SFSF folder is an unknown format: the two buildings are read.
    assert!(
        l.set.sfsf_warnings().is_empty(),
        "the SFSF reader understood the building JSON: {:?}",
        l.set.sfsf_warnings()
    );
    assert_no_sample_errors(&l);
}

#[test]
fn sweeping_strikes_cleaves_the_nine_cells_around_the_blow() {
    let Some(mut l) = load("sweep") else {
        return;
    };
    l.world.insert(1, unit(1, Cell::new(30, 30)));
    for (id, cell) in [
        (2u16, Cell::new(31, 30)), // the blow's target
        (3, Cell::new(31, 31)),    // a diagonal neighbour, inside the nine cells
        (4, Cell::new(30, 31)),    // a side neighbour
        (5, Cell::new(29, 30)),    // a friend of the attacker: never cleaved
        (6, Cell::new(34, 30)),    // a hostile three cells away: outside the nine cells
    ] {
        l.world.insert(id, unit(if id == 5 { 1 } else { 2 }, cell));
    }
    l.world
        .add_spell(9001, SpellTarget::figure(1), SpellTarget::figure(1))
        .expect("the buff's slot");

    let damage = melee_hit(&mut l, 1, 2, 40);
    assert_eq!(damage, 40, "the blow itself is unchanged");
    l.world.deal_damage_as(1, 2, damage, false, Blow::Melee);
    step_and_pump(&mut l, 0);

    assert_eq!(life_of(&l.world, 2), 60, "the target takes the blow once");
    assert_eq!(
        life_of(&l.world, 3),
        80,
        "the diagonal neighbour is cleaved"
    );
    assert_eq!(life_of(&l.world, 4), 80, "the side neighbour is cleaved");
    assert_eq!(life_of(&l.world, 5), 100, "a friend is not cleaved");
    assert_eq!(life_of(&l.world, 6), 100, "three cells away is outside");
    assert_no_sample_errors(&l);
}

#[test]
fn thorn_armament_spends_mana_and_casts_its_sub_spell() {
    let Some(mut l) = load("thorn") else {
        return;
    };
    l.world.insert(1, unit(1, Cell::new(30, 30)));
    l.world.insert(2, unit(2, Cell::new(31, 30)));
    l.world
        .add_spell(9002, SpellTarget::figure(1), SpellTarget::figure(1))
        .expect("the aura's slot");

    let damage = melee_hit(&mut l, 1, 2, 10);
    assert_eq!(damage, 10);
    step_and_pump(&mut l, 0);
    assert_eq!(mana_used(&l.world, 1), 20, "params[0] mana per blow");
    assert!(
        l.world.has_spell_line(2, 249),
        "params[1] (9007, line 249) went onto the target"
    );

    // Short of the cost, the aura's next pass ends it (the ten-tick check).
    if let Some(f) = l.world.figure_mut(1) {
        f.stats.mana.base = 10;
    }
    step_and_pump(&mut l, 10);
    assert!(
        !l.world.has_spell_line(1, 244),
        "the aura ended when the mana ran out"
    );
    assert_eq!(mana_used(&l.world, 1), 20, "no mana was spent by the check");
    assert_no_sample_errors(&l);
}

#[test]
fn mass_recall_moves_the_owners_warriors_to_the_caster() {
    let Some(mut l) = load("recall") else {
        return;
    };
    l.world.rts.monuments.insert(
        7,
        Monument {
            object: 7,
            kind: 0x303,
            cell: Cell::new(40, 40),
            angle: 0,
            owner: 1,
            capacity: 0,
            timer: 0,
            exit: None,
            progress: 0,
            duration: 0,
            power: 0,
            power_max: 0,
            queue: VecDeque::new(),
        },
    );
    // A bindstone the player holds is not a race monument and must not answer.
    l.world.rts.monuments.insert(
        8,
        Monument {
            object: 8,
            kind: 0x301,
            cell: Cell::new(41, 41),
            angle: 0,
            owner: 1,
            capacity: 0,
            timer: 0,
            exit: None,
            progress: 0,
            duration: 0,
            power: 0,
            power_max: 0,
            queue: VecDeque::new(),
        },
    );

    l.world.insert(900, unit(1, Cell::new(69, 265)));
    let mut warrior = unit(1, Cell::new(45, 45));
    warrior.job.task = 11;
    l.world.insert(901, warrior);
    let mut second = unit(1, Cell::new(46, 45));
    second.job.task = 11;
    l.world.insert(902, second);
    l.world.insert(903, unit(1, Cell::new(44, 45))); // not an army kind
    let mut foreign = unit(2, Cell::new(44, 46));
    foreign.job.task = 11;
    l.world.insert(904, foreign);

    l.world
        .add_spell(9003, SpellTarget::figure(900), SpellTarget::figure(900))
        .expect("the recall's slot");
    step_and_pump(&mut l, 1);

    let a = l.world.figure(901).expect("901").cell;
    let b = l.world.figure(902).expect("902").cell;
    assert_ne!(a, Cell::new(45, 45), "the first warrior moved");
    assert_ne!(b, Cell::new(46, 45), "the second warrior moved");
    assert_ne!(a, b, "two figures never share a cell");
    for cell in [a, b] {
        assert!(
            cell.x.abs_diff(69) <= 10 && cell.y.abs_diff(265) <= 10,
            "the warrior is near the caster: {cell:?}"
        );
    }
    assert_eq!(l.world.figure(900).expect("900").cell, Cell::new(69, 265));
    assert_eq!(
        l.world.figure(903).expect("903").cell,
        Cell::new(44, 45),
        "a figure that is not a warrior stays"
    );
    assert_eq!(
        l.world.figure(904).expect("904").cell,
        Cell::new(44, 46),
        "another owner's warrior stays"
    );
    assert_no_sample_errors(&l);
}

#[test]
fn empower_rune_spends_the_mana_and_raises_the_rune_power() {
    let Some(mut l) = load("empower") else {
        return;
    };
    l.world.rts.power.insert(1, (5_000, 10_000));
    l.world.insert(1, unit(1, Cell::new(30, 30)));
    l.world
        .add_spell(9004, SpellTarget::figure(1), SpellTarget::figure(1))
        .expect("the spell's slot");

    step_and_pump(&mut l, 1);
    assert_eq!(
        mana_used(&l.world, 1),
        1000,
        "the first tick drains the mana"
    );
    assert_eq!(l.world.rts.power_of(1).0, 5_250, "the first step's power");

    step_and_pump(&mut l, 10); // params[1] 1000 ms = 10 ticks
    assert_eq!(l.world.rts.power_of(1).0, 5_500);
    step_and_pump(&mut l, 10);
    assert_eq!(l.world.rts.power_of(1).0, 5_750, "three steps, params[2]");
    assert_eq!(mana_used(&l.world, 1), 1000, "the mana is paid once");
    step_and_pump(&mut l, 10);
    assert_eq!(
        l.world.rts.power_of(1).0,
        5_750,
        "the spell stops after params[2] steps"
    );
    assert!(
        !l.world.has_spell_line(1, 246),
        "the slot is released when the last step is done"
    );
    assert_no_sample_errors(&l);
}

#[test]
fn the_two_orbs_always_proc_and_other_enchants_keep_the_engine_chance() {
    let Some(mut l) = load("orbs") else {
        return;
    };
    l.world.insert(1, unit(1, Cell::new(30, 30)));
    l.world.insert(2, unit(2, Cell::new(31, 30)));
    // The engine's own chance with no dexterity and no intelligence: 0 * 5 + 0 * 5 + 500.
    let engine = 500u16;
    let oracle = l
        .world
        .handlers
        .script
        .enchant_chance(1, 2, 9005, 247, engine);
    assert_eq!(oracle, 10_000, "Orb of Pain always procs");
    let thorns = l
        .world
        .handlers
        .script
        .enchant_chance(1, 2, 9006, 248, engine);
    assert_eq!(thorns, 10_000, "Orb of Thorns always procs");
    let other = l
        .world
        .handlers
        .script
        .enchant_chance(1, 2, 9007, 20, engine);
    assert_eq!(other, engine, "any other enchant keeps the engine's number");

    // The weapon-effect rows the chance is rolled for (chunk 2014, one set of three per item).
    let db = l
        .set
        .load_database(&l.install.join("data").join("GameData.cff"))
        .expect("the merged database with the sample's item rows");
    let effects = |item: u16| {
        let mut slots: Vec<(u8, u16)> = db
            .table(2014)
            .expect("the item-effect rows")
            .find_u16("ItemID", item)
            .iter()
            .filter_map(|r| Some((r.u8("Count")?, r.u16("SpellID")?)))
            .collect();
        slots.sort();
        slots
    };
    assert_eq!(effects(9008), vec![(1, 9005), (2, 0), (3, 0)]);
    assert_eq!(effects(9009), vec![(1, 9006), (2, 0), (3, 0)]);
    assert_no_sample_errors(&l);
}

#[test]
fn the_two_buildings_arrive_as_rows_outlines_and_costs() {
    let Some(l) = load("buildings") else {
        return;
    };
    let cff = l.install.join("data").join("GameData.cff");
    let db = l
        .set
        .load_database(&cff)
        .expect("the merged database again for the outline rows");
    let buildings = db.table(2029).expect("the building rows");
    let one = |id: u16| {
        let rows = buildings.find_u16("BuildingID", id);
        assert_eq!(rows.len(), 1, "building {id} is one row");
        rows[0]
    };
    assert_eq!(one(214).u8("RaceID"), Some(111));
    assert_eq!(one(214).u16("LifePoints"), Some(400));
    assert_eq!(one(214).u8("OutlineCount"), Some(1));
    assert_eq!(one(215).u16("LifePoints"), Some(900));
    assert_eq!(one(215).u8("MaxWorkers"), Some(2));
    assert_eq!(one(215).u16("DependentBuildingID"), Some(214));

    let costs: Vec<(u8, u16)> = db
        .table(2031)
        .expect("the cost rows")
        .find_u16("BuildingID", 214)
        .iter()
        .filter_map(|r| Some((r.u8("GoodID")?, r.u16("Amount")?)))
        .collect();
    assert_eq!(costs, vec![(1, 120), (2, 80)], "wood and stone");

    let footprints = FootprintCatalog::from_database(&db);
    for (id, points) in [(214u8, 4usize), (215, 4)] {
        let shape = footprints
            .buildings
            .get(&id)
            .unwrap_or_else(|| panic!("the footprint of building {id}"));
        assert!(shape.valid, "building {id} has a real outline");
        assert_eq!(shape.outlines[0].len(), points, "building {id}'s points");
        assert!(
            shape.mask(0).cells().count() > 0,
            "building {id} blocks cells"
        );
    }
    assert_no_sample_errors(&l);
}
