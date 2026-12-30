// SPDX-License-Identifier: GPL-3.0-or-later
//! Every spell line the `restored-wares` option of `restored-content` sells (RESTORE-02-28), cast the way a
//! player gets to cast it: the line's own restored scroll goes into the backpack, is learned into
//! the book, is memorised under the equip check with a hero who has the school, and is ordered
//! with the cast command through the world's own step - at the lowest and the highest level the
//! mod sells. Each line then has to show its handler's effect, the mana paid and the cooldown.
//! Skips without the install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sf_data::Database;
use sf_game::battle::{BattleRules, RaceBattle};
use sf_game::commands::{Command, CommandResult};
use sf_game::figure::KIND_AVATAR;
use sf_game::handlers::{ResistContext, RollSource, SwingContext, SwingRoll};
use sf_game::items::ItemCatalog;
use sf_game::loot::LootCatalog;
use sf_game::orders::{CastTarget, Order, OrderMode};
use sf_game::spells::{CastError, SpellCatalog, SpellTarget};
use sf_game::stats::AttributeId as A;
use sf_game::{Cell, Figure, GameRng, GridPlanner, JobId, JobTable, MapGrid, World};

const FIRST_ITEM: u16 = 30000;
const HERO: u16 = 1;
const BEAST: u16 = 2;
const FRIEND: u16 = 3;
/// A second beast inside an area spell's radius.
const BEAST_TWO: u16 = 4;
const OWNER: u16 = 1;

/// Nothing is resisted, and every blow rolls 400 (a beast has 1000 life).
struct Certain;

impl RollSource for Certain {
    fn swing(&mut self, _: &mut GameRng, _: &SwingContext) -> SwingRoll {
        SwingRoll {
            raw: 400,
            hit: true,
        }
    }
    fn resisted(&mut self, _: &mut GameRng, _: &ResistContext) -> bool {
        false
    }
}

/// The install's own job times: a melee blow lands on the attack movie's clock.
fn job_table(install: &Path) -> JobTable {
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
    JobTable::from_des(&sf_assets::DesDocument::parse(&bytes).unwrap()).unwrap()
}

/// A restored line's levels: level -> (scroll, rune, requirement rows).
type Levels = BTreeMap<u8, (u16, u16, Vec<[u8; 3]>)>;

struct Data {
    jobs: JobTable,
    db: Database,
    lines: BTreeMap<u16, Levels>,
}

fn data() -> Option<Data> {
    let install = std::env::var_os("SPELLFORCE_INSTALL").map_or_else(
        || PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard"),
        PathBuf::from,
    );
    let cff = install.join("data").join("GameData.cff");
    if !cff.is_file() {
        return None;
    }
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/mods/restored-content");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/restored-spells")
        .join(std::process::id().to_string());
    std::fs::create_dir_all(&root).unwrap();
    let list = serde_json::json!({
        "mods": [ { "id": "restored-content", "path": folder.to_string_lossy() } ]
    });
    std::fs::write(root.join("mods.json"), list.to_string()).unwrap();
    let set = sf_mod::ModSet::resolve_with(&root, None).with_option(
        "restored-content",
        "restored-wares",
        1,
    );
    assert_eq!(set.ids(), ["restored-content"], "{:?}", set.notes());
    let db = set.load_database(&cff).unwrap();
    let pair = |chunk: u16, a: &str, b: &str| -> BTreeMap<u16, u16> {
        db.table(chunk)
            .unwrap()
            .iter()
            .map(|r| (r.u16(a).unwrap(), r.u16(b).unwrap()))
            .collect()
    };
    let change = pair(2013, "ItemID", "NewItemID");
    let casts = pair(2018, "ItemID", "SpellID");
    let line_of = pair(2002, "SpellID", "SpellLine");
    let mut requires: BTreeMap<u16, Vec<[u8; 3]>> = BTreeMap::new();
    for r in db.table(2017).unwrap().iter() {
        requires.entry(r.u16("ItemID").unwrap()).or_default().push([
            r.u8("SkillMajorID").unwrap(),
            r.u8("SkillMinorID").unwrap(),
            r.u8("SkillLevel").unwrap(),
        ]);
    }
    let mut lines: BTreeMap<u16, Levels> = BTreeMap::new();
    for (&scroll, &rune) in change.iter().filter(|(s, _)| **s >= FIRST_ITEM) {
        let line = line_of[&casts[&rune]];
        let rows = requires[&rune].clone();
        lines
            .entry(line)
            .or_default()
            .insert(rows[0][2], (scroll, rune, rows));
    }
    Some(Data {
        jobs: job_table(&install),
        db,
        lines,
    })
}

fn figure(owner: u16, race: u8, cell: Cell, level: u8) -> Figure {
    let mut f = Figure {
        cell,
        destination: cell,
        owner,
        race,
        level,
        unit_id: 750,
        ..Figure::default()
    };
    for id in A::ALL {
        f.stats.get_mut(id).base = 50;
    }
    for id in [A::WalkSpeed, A::FightSpeed, A::CastSpeed] {
        f.stats.get_mut(id).base = 100;
    }
    f.stats.life.base = 1000;
    f.stats.mana.base = 5000;
    f.job.id = JobId::WARRIOR_NOTHING;
    f.melee.min_range = 1;
    f.melee.max_range = 1;
    f
}

/// A level-50 hero and a friend of race 1, two hostile beasts of race 2 beside them.
fn arena(db: &Database, jobs: &JobTable) -> World {
    let mut world = World::new(MapGrid::flat(64), jobs.clone());
    world.handlers.spells = SpellCatalog::from_database(db);
    world.handlers.rolls = Box::new(Certain);
    world.loot.catalog = Some(LootCatalog::from_database(db));
    let race = |faction| RaceBattle {
        faction,
        vis_day: 10,
        vis_night: 10,
        blunt: 100,
        slash: 100,
        ..RaceBattle::default()
    };
    world.set_battle_rules(BattleRules::from_rows(
        &[(1, race(1)), (2, race(2))],
        &[((1, 2), -100), ((2, 1), -100), ((1, 1), 100), ((2, 2), 100)],
    ));
    let mut hero = figure(OWNER, 1, Cell::new(20, 20), 50);
    hero.job.task = KIND_AVATAR;
    hero.stats.charisma.base = 40;
    world.insert(HERO, hero);
    world.insert(BEAST, figure(0, 2, Cell::new(21, 20), 10));
    world.insert(FRIEND, figure(OWNER, 1, Cell::new(20, 21), 10));
    world.insert(BEAST_TWO, figure(0, 2, Cell::new(22, 21), 10));
    world
}

/// The scroll into the backpack, into the book, onto memory slot 0: the player's own path.
fn learn(world: &mut World, db: &Database, scroll: u16, rune: u16, school: &[[u8; 3]]) -> u16 {
    let rules = ItemCatalog::from_database(db);
    // A hero without the school cannot memorise it.
    let mut bag = sf_game::Inventory::default();
    bag.add(scroll, 1, false);
    world.loot.set_inventory(OWNER, bag);
    let at = world
        .loot
        .inventory(OWNER)
        .unwrap()
        .entries
        .iter()
        .position(|e| e.item == scroll)
        .unwrap();
    let installed = world.learn_spell(OWNER, at, &rules).unwrap();
    assert_eq!(installed, rune, "the scroll teaches its own rune");
    world.xp.set_abilities(OWNER, vec![[0xFF; 3]]);
    assert!(
        world
            .memorise_spell(OWNER, 0, HERO, rune, Some(0), &rules)
            .is_err(),
        "rune {rune} is refused without the school"
    );
    world.xp.set_abilities(OWNER, school.to_vec());
    world
        .memorise_spell(OWNER, 0, HERO, rune, Some(0), &rules)
        .unwrap_or_else(|e| panic!("rune {rune} with {school:?}: {e:?}"));
    let spell = world.handlers.spells.spell_of_item(rune).unwrap();
    // Memorising starts the spell's recharge (SPELL-01-53): wait it out before any cast.
    while world.own_recharge_left(HERO, spell) > 0 {
        step(world);
    }
    spell
}

fn step(world: &mut World) {
    world.step(&mut GridPlanner);
}

/// Order the cast and step until `done`; returns the mana of the first payment and the recharge
/// the spell had on the tick it was paid.
fn cast(
    world: &mut World,
    spell: u16,
    target: CastTarget,
    what: &str,
    done: &mut dyn FnMut(&World) -> bool,
) -> (u16, u64) {
    let result = Command::Cast {
        caster: HERO,
        spell,
        target,
        queued: false,
    }
    .apply(world);
    assert!(
        matches!(result, CommandResult::Cast(Ok(()))),
        "{what}: {result:?}"
    );
    let before = world.figure(HERO).unwrap().stats.mana.used;
    let mut paid = 0;
    let mut recharge = 0;
    for _ in 0..300 {
        step(world);
        let used = world.figure(HERO).unwrap().stats.mana.used;
        if paid == 0 && used > before {
            paid = used - before;
            recharge = world.recharge_left(HERO, spell);
        }
        if done(world) {
            return (paid, recharge);
        }
    }
    panic!("{what}: the effect never showed (mana paid {paid})");
}

fn stat(world: &World, figure: u16, id: A) -> i32 {
    i32::from(world.figure(figure).unwrap().stats.get(id).max())
}

/// What one line's handler must do.
enum Effect {
    /// (stats, sign, the figure aimed at, the figures changed, figures left alone)
    Stats(&'static [A], i32, u16, &'static [u16], &'static [u16]),
    Regenerate,
    Forget,
    ShiftLife,
    Riposte,
    CriticalHits,
}

/// Plague Area's six (SPELL-01, 0x00742700).
const SIX: &[A] = &[
    A::Strength,
    A::Agility,
    A::Dexterity,
    A::Stamina,
    A::FightSpeed,
    A::WalkSpeed,
];
/// An area curse has no side test: everyone in its radius, the caster included.
const EVERYONE: &[u16] = &[BEAST, BEAST_TWO, HERO, FRIEND];
const NOBODY: &[u16] = &[];
const ENEMY: &[u16] = &[BEAST];
const ALLY: &[u16] = &[FRIEND];
const OURS: &[u16] = &[HERO, FRIEND];
const THEIRS: &[u16] = &[BEAST, BEAST_TWO];

fn effect_of(line: u16) -> Effect {
    use Effect::Stats;
    match line {
        4 => Stats(&[A::WalkSpeed], -1, BEAST, ENEMY, OURS),
        34 => Stats(&[A::Agility], -1, BEAST, ENEMY, OURS),
        35 => Stats(&[A::Strength], -1, BEAST, ENEMY, OURS),
        37 => Stats(&[A::WalkSpeed], -1, BEAST, EVERYONE, NOBODY),
        38 => Stats(&[A::Agility], -1, BEAST, EVERYONE, NOBODY),
        40 => Stats(SIX, -1, BEAST, EVERYONE, NOBODY),
        48 => Stats(&[A::WalkSpeed], 1, FRIEND, ALLY, THEIRS),
        49 => Stats(&[A::WalkSpeed], 1, FRIEND, EVERYONE, NOBODY),
        50 => Stats(&[A::Agility], 1, FRIEND, ALLY, THEIRS),
        51 => Stats(&[A::Agility], 1, FRIEND, EVERYONE, NOBODY),
        52 => Stats(&[A::Strength], 1, FRIEND, ALLY, THEIRS),
        53 => Stats(&[A::Strength], 1, FRIEND, EVERYONE, NOBODY),
        54 => Stats(&[A::Armor], 1, FRIEND, ALLY, THEIRS),
        64 => Stats(&[A::Wisdom], 1, FRIEND, ALLY, THEIRS),
        65 => Stats(&[A::Wisdom], 1, FRIEND, ALLY, THEIRS),
        99 => Stats(&[A::Stamina], -1, BEAST, ENEMY, OURS),
        100 => Stats(&[A::Dexterity], -1, BEAST, ENEMY, OURS),
        101 => Stats(&[A::FightSpeed], -1, BEAST, ENEMY, OURS),
        116 => Stats(&[A::Dexterity], 1, FRIEND, ALLY, THEIRS),
        117 => Stats(&[A::Stamina], 1, FRIEND, ALLY, THEIRS),
        118 => Stats(&[A::FightSpeed], 1, FRIEND, ALLY, THEIRS),
        56 => Effect::Regenerate,
        62 => Effect::Forget,
        220 => Effect::ShiftLife,
        221 => Effect::Riposte,
        222 => Effect::CriticalHits,
        other => panic!("line {other} has no expected effect"),
    }
}

fn used(world: &World, figure: u16) -> u16 {
    world.figure(figure).unwrap().stats.life.used
}

fn run_line(d: &Data, line: u16, level: u8, scroll: u16, rune: u16, school: &[[u8; 3]]) -> String {
    let what = format!("line {line} level {level}");
    let mut w = arena(&d.db, &d.jobs);
    let spell = learn(&mut w, &d.db, scroll, rune, school);
    let row = w.handlers.spells.row(spell).expect("the spell row").clone();
    assert_eq!(row.line, line, "{what}");
    let cost = w.handlers.spells.mana_cost(w.figure(HERO).unwrap(), &row);
    let paid;
    let mut recharge = 0;
    let shown;
    match effect_of(line) {
        Effect::Stats(stats, sign, aim, changed, alone) => {
            let before: Vec<Vec<i32>> = (HERO..=BEAST_TWO)
                .map(|f| stats.iter().map(|s| stat(&w, f, *s)).collect())
                .collect();
            let was = |f: u16| before[usize::from(f - 1)].clone();
            let now =
                |w: &World, f: u16| -> Vec<i32> { stats.iter().map(|s| stat(w, f, *s)).collect() };
            let moved = |w: &World, f: u16| {
                now(w, f)
                    .iter()
                    .zip(was(f))
                    .all(|(n, b)| (n - b).signum() == sign)
            };
            (paid, recharge) = cast(&mut w, spell, CastTarget::Figure(aim), &what, &mut |w| {
                changed.iter().all(|f| moved(w, *f))
            });
            for f in alone {
                assert_eq!(now(&w, *f), was(*f), "{what}: figure {f} is left alone");
            }
            shown = format!(
                "{:?} {} -> {} on {} figure(s)",
                stats[0],
                was(changed[0])[0],
                now(&w, changed[0])[0],
                changed.len()
            );
        }
        Effect::Regenerate => {
            w.figure_mut(FRIEND).unwrap().stats.life.used = 600;
            (paid, recharge) = cast(&mut w, spell, CastTarget::Figure(FRIEND), &what, &mut |w| {
                used(w, FRIEND) < 590
            });
            shown = format!("damage 600 -> {}", used(&w, FRIEND));
        }
        Effect::Forget => {
            // The beast hates the hero; Forget lowers or drops that hate by chance
            // (Params[0..4] are the bands), so it is cast until it takes.
            let hate = |w: &World| {
                w.figure(BEAST)
                    .unwrap()
                    .hate
                    .iter()
                    .find(|h| h.figure == HERO)
                    .map_or(0, |h| h.hate)
            };
            w.provoke(HERO, BEAST, 900);
            let start = w.tick;
            let full = hate(&w);
            assert!(full > 0, "{what}: the beast hates the hero");
            let mut first = 0;
            let mut casts = 0;
            while hate(&w) >= full && casts < 40 {
                for _ in 0..200 {
                    if w.can_cast(HERO, spell, BEAST) != Err(CastError::Recharging) {
                        break;
                    }
                    step(&mut w);
                }
                let before = w.figure(HERO).unwrap().stats.mana.used;
                w.try_order_cast(HERO, spell, BEAST).expect("the cast");
                for _ in 0..80 {
                    step(&mut w);
                    let now = w.figure(HERO).unwrap().stats.mana.used;
                    if now > before {
                        if first == 0 {
                            first = now - before;
                        }
                        break;
                    }
                }
                for _ in 0..5 {
                    step(&mut w);
                }
                casts += 1;
            }
            // Hate also cools by itself, so the measure is a second world run the same
            // ticks with no cast. `w` has already stepped in learn() to wait out the
            // memorising recharge (SPELL-01-53), so compare each world's elapsed ticks from
            // its own start rather than subtracting the fresh world's tick from w's.
            let mut control = arena(&d.db, &d.jobs);
            let control_start = control.tick;
            control.provoke(HERO, BEAST, 900);
            while control.tick - control_start < w.tick - start {
                step(&mut control);
            }
            assert!(
                hate(&w) < hate(&control),
                "{what}: hate {} with Forget, {} without, after {casts} casts",
                hate(&w),
                hate(&control)
            );
            paid = first;
            shown = format!(
                "hate {full} -> {} after {casts} cast(s); {} without a cast",
                hate(&w),
                hate(&control)
            );
        }
        Effect::ShiftLife => {
            w.figure_mut(HERO).unwrap().stats.life.used = 500;
            (paid, recharge) = cast(&mut w, spell, CastTarget::Figure(HERO), &what, &mut |w| {
                used(w, HERO) < 500 && used(w, FRIEND) > 0
            });
            shown = format!(
                "hero damage 500 -> {}, the friend gave {}",
                used(&w, HERO),
                used(&w, FRIEND)
            );
        }
        Effect::Riposte => {
            (paid, recharge) = cast(&mut w, spell, CastTarget::Figure(HERO), &what, &mut |w| {
                w.has_spell_line(HERO, 221)
            });
            let beast_before = used(&w, BEAST);
            let hero_before = used(&w, HERO);
            w.issue(
                BEAST,
                Order::Attack {
                    target: HERO,
                    all: false,
                    forced: true,
                },
                OrderMode::Now,
            );
            for _ in 0..200 {
                step(&mut w);
                if used(&w, BEAST) > beast_before {
                    break;
                }
            }
            let back = used(&w, BEAST) - beast_before;
            let took = used(&w, HERO) - hero_before;
            assert!(back > 0, "{what}: nothing went back to the attacker");
            assert!(back > took, "{what}: {back} back, {took} taken");
            shown = format!("of a blow the hero took {took}, {back} went back");
        }
        Effect::CriticalHits => {
            (paid, recharge) = cast(&mut w, spell, CastTarget::Figure(HERO), &what, &mut |w| {
                w.has_spell_line(HERO, 222)
            });
            w.issue(
                HERO,
                Order::Attack {
                    target: BEAST,
                    all: false,
                    forced: true,
                },
                OrderMode::Now,
            );
            let mut dead = false;
            for _ in 0..200 {
                step(&mut w);
                dead = w
                    .figure(BEAST)
                    .is_none_or(|b| b.is_free() || b.has_flag(sf_game::figure::figure_flags::DEAD));
                if dead {
                    break;
                }
            }
            let (h, b) = (w.figure(HERO).unwrap(), w.figure(BEAST));
            assert!(
                dead,
                "{what}: one blow did not kill the weaker beast: hero job {:?} mark {} flags {:x}, beast damage {:?}",
                h.job.id,
                w.has_spell_line(HERO, 222),
                h.flags,
                b.map(|b| b.stats.life.used)
            );
            shown = "a 400 blow killed a beast with 1000 life".to_string();
        }
    }
    assert_eq!(paid, cost, "{what}: mana paid");
    // The cooldown: on the tick the mana is paid the spell is recharging. (Forget is cast
    // again and again above, through the same wait.)
    if !matches!(effect_of(line), Effect::Forget) && row.recast_ms >= 1000 {
        assert!(
            recharge > 0,
            "{what}: no cooldown (recast {} ms)",
            row.recast_ms
        );
    }
    format!(
        "{what}: spell {spell}, mana {paid}, recast {} ms, {shown}",
        row.recast_ms
    )
}

#[test]
fn every_restored_line_is_learned_from_its_scroll_and_cast_with_its_effect() {
    let Some(d) = data() else {
        println!("skip: install absent");
        return;
    };
    assert_eq!(d.lines.len(), 26, "{:?}", d.lines.keys());
    let mut failures = Vec::new();
    for (&line, levels) in &d.lines {
        let low = levels.iter().next().unwrap();
        let high = levels.iter().next_back().unwrap();
        let mut both = vec![low];
        if high.0 != low.0 {
            both.push(high);
        }
        for (&level, (scroll, rune, school)) in both {
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_line(&d, line, level, *scroll, *rune, school)
            }));
            match ran {
                Ok(report) => println!("{report}"),
                Err(e) => failures.push(
                    e.downcast_ref::<String>()
                        .cloned()
                        .unwrap_or_else(|| format!("line {line} level {level}")),
                ),
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Why line 55, Remove Curse, is not sold: its handler frees the cured curse without undoing it
/// (0x007449A0, SPELL-01 "Cure"), so the penalty outlives the curse's own time for good. A curse
/// left alone ends and gives the attribute back; a cured one never does.
#[test]
fn remove_curse_makes_a_curse_permanent_so_it_is_not_sold() {
    let Some(d) = data() else {
        println!("skip: install absent");
        return;
    };
    assert!(!d.lines.contains_key(&55), "line 55 is not sold");
    // The line's level-12 cure: it takes a level-1 curse without a roll (SPELL-01 "Cure": at
    // once when the curse's level is at most Params[0]).
    let cure = 773u16;
    assert!(d
        .db
        .table(2002)
        .unwrap()
        .iter()
        .any(|r| r.u16("SpellID") == Some(cure) && r.u16("SpellLine") == Some(55)));
    let walk_after = |cured: bool| {
        let mut w = arena(&d.db, &d.jobs);
        let full = stat(&w, FRIEND, A::WalkSpeed);
        // Slowness (line 4's first spell, 30 seconds).
        w.add_spell(23, SpellTarget::figure(BEAST), SpellTarget::figure(FRIEND))
            .expect("the curse's slot");
        for _ in 0..5 {
            step(&mut w);
        }
        assert!(stat(&w, FRIEND, A::WalkSpeed) < full, "cursed");
        if cured {
            w.add_spell(cure, SpellTarget::figure(HERO), SpellTarget::figure(FRIEND))
                .expect("the cure's slot");
            for _ in 0..20 {
                step(&mut w);
            }
            assert!(
                !w.has_spell_line(FRIEND, 4),
                "cured long before its 30 seconds are over"
            );
        }
        for _ in 0..600 {
            step(&mut w);
        }
        assert!(!w.has_spell_line(FRIEND, 4), "the curse is gone");
        (full, stat(&w, FRIEND, A::WalkSpeed))
    };
    let (full, left_alone) = walk_after(false);
    assert_eq!(left_alone, full, "an uncured curse wears off");
    let (full, cured) = walk_after(true);
    assert!(
        cured < full,
        "a cured curse's penalty stays: {cured} of {full}"
    );
}

/// RESTORE-02-34: each of the twenty restored hero runes is a whole hero in the
/// engine: its board item, its creature's level, abilities, spells and a figure with stats - and
/// the shop requirement of the shipped hero runes (the creature's level plus three).
#[test]
fn every_restored_hero_rune_builds_its_hero() {
    let Some(d) = data() else {
        println!("skip: install absent");
        return;
    };
    let heroes = sf_game::heroes::HeroCatalog::from_database(&d.db);
    let mut w = arena(&d.db, &d.jobs);
    w.units = Some(std::sync::Arc::new(
        sf_game::units::UnitCatalog::from_database(&d.db),
    ));
    let rules = ItemCatalog::from_database(&d.db);
    for rune in 3438u16..=3457 {
        assert!(
            heroes.board_item_of(rune).is_some(),
            "{rune}: no board item"
        );
        let record = heroes
            .record_for(rune)
            .unwrap_or_else(|| panic!("{rune}: no hero record"));
        let creature = heroes.creature(record.creo).expect("the creature");
        assert!(
            matches!(record.level, 20 | 25),
            "{rune}: level {}",
            record.level
        );
        assert!(
            record.abilities.iter().any(|a| a[0] != 0xFF),
            "{rune}: abilities"
        );
        assert!(!creature.spells.is_empty(), "{rune}: spells");
        let figure = w.hero_figure(OWNER, 0, &record);
        assert_eq!(figure.level, record.level, "{rune}");
        assert!(figure.stats.life.max() > 0, "{rune}: life");
        assert!(figure.stats.strength.max() > 0, "{rune}: strength");
        assert!(
            rules.requirements_met(rune, record.level + 3, &[]),
            "{rune}: a hero three levels over the creature may use it"
        );
        assert!(
            !rules.requirements_met(rune, record.level + 2, &[]),
            "{rune}: two over is not enough"
        );
    }
}
