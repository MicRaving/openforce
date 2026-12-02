// SPDX-License-Identifier: GPL-3.0-or-later
//! The draft classes of the census that needed a focused proof (SCRIPT-02-25): the unit change's
//! scale (SCRIPT-02-03, 0xFDB -> 0x00700C45), the enemy circle's hostility (0x008E7BC0) and the
//! construction record's race (0x1002). Each fires the class the way a map script builds it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::{Cell, GridPlanner, JobTable, MapGrid, World};

/// A machine with one transition `a -> b` and one action on it.
fn action(api: &mut sf_scriptapi::ScriptApi, machine: &str, npc: u32, src: &str) {
    api.eval(&format!(
        r#"m = GdsMain:CreateStateMachine("{machine}", 1, {npc}, 0, 0)"#
    ))
    .unwrap();
    api.eval(r#"a = m:CreateState(0, "a")"#).unwrap();
    api.eval(r#"b = m:CreateState(0, "b")"#).unwrap();
    api.eval(r#"t = a:CreateTransition("go", b)"#).unwrap();
    api.eval(&format!("t:AddAction({src})")).unwrap();
}

fn run(api: &mut sf_scriptapi::ScriptApi, world: &mut World, ticks: u64) {
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
        api.pump(world);
    }
}

/// 0xFDB -> 0x00700C45: the rebuild stamps the figure's **kind** (`0x006B7110` with 11, or 17 for
/// a merchant, `0x0066C790`) and leaves its **head** alone (no write of record +0xB6 in the
/// rebuild; only creation `0x006F6082 -> 0x006B6B30` and a save's load set it).
#[test]
fn a_changed_unit_takes_the_units_kind_and_keeps_its_head() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some(units) = common::unit_catalog(&install) else {
        eprintln!("skipped: no unit table");
        return;
    };
    // Two ordinary units (kind 11) whose creature rows name different heads, so the head a change
    // keeps is not the one the new row would give.
    let mut pair = None;
    'rows: for a in units.unit_ids() {
        let Some(fa) = units.build_figure(a, Cell::new(10, 10), 0, 7) else {
            continue;
        };
        for b in units.unit_ids() {
            if units.kind_of(b) != 11 {
                continue;
            }
            let Some(fb) = units.build_figure(b, Cell::new(10, 10), 0, 7) else {
                continue;
            };
            if fa.head != 0 && fb.head != 0 && fa.head != fb.head {
                pair = Some((a, b, fa.head, fb.head));
                break 'rows;
            }
        }
    }
    let Some((unit_a, unit_b, head_a, head_b)) = pair else {
        eprintln!("skipped: the table has no two units of different heads");
        return;
    };
    println!("unit {unit_a} (head {head_a}) -> unit {unit_b} (head {head_b})");
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.units = Some(units.clone());
    let Some(figure) = units.build_figure(unit_a, Cell::new(10, 10), 0, 7) else {
        eprintln!("skipped: unit {unit_a} has no figure");
        return;
    };
    world.insert(3, figure);
    // The old figure is a civilian (kind 1) with the old row's head.
    world.figure_mut(3).unwrap().job.task = 1;
    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(&world));
    action(
        &mut api,
        "_NPC_7",
        7,
        &format!("ChangeUnit{{NpcId = 7, Unit = {unit_b}, ChangeLevel = FALSE}}"),
    );
    run(&mut api, &mut world, 3);
    let f = world.figure(3).expect("the figure stays");
    assert_eq!(f.unit_id, unit_b, "the unit id is the new row's");
    assert_eq!(f.job.task, 11, "the kind is the engine's 0xB (0x006B7110)");
    assert_eq!(
        f.head, head_a,
        "the rebuild writes no head: the old row's stays (record +0xB6)"
    );
}

/// 0xFDB -> 0x00700C45: the figure keeps its **race** byte (record +0x1A) - the rebuild writes
/// the unit id, level, stats and equipment only, and none of its writers calls the race setter
/// 0x006B6DD0 (RTS-01-127). The two pairs are shipped scripts' `ChangeUnit` calls
/// (P10/n2189.lua:20 npc 2189 -> unit 926; P107/n5668.lua:24 npc 5668 -> unit 1586); a figure of
/// another race changed into the pair's unit keeps its own race, so the NPC does not turn hostile.
#[test]
fn a_changed_scripted_unit_keeps_its_race() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some(units) = common::unit_catalog(&install) else {
        eprintln!("skipped: no unit table");
        return;
    };
    for (npc, unit) in [(2189u16, 926u16), (5668, 1586)] {
        let target_race = units.unit(unit).map(|u| u.race);
        let Some(target_race) = target_race else {
            eprintln!("skipped: unit {unit} is not in the table");
            return;
        };
        // A real unit row of a different race as the figure's own (the placed NPC's).
        let Some(old_unit) = units.unit_ids().find(|u| {
            units.unit(*u).is_some_and(|d| d.race != target_race) && units.is_spawnable(*u)
        }) else {
            eprintln!("skipped: no second race");
            return;
        };
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        world.units = Some(units.clone());
        let Some(figure) = units.build_figure(old_unit, Cell::new(10, 10), 0, npc.into()) else {
            eprintln!("skipped: unit {old_unit} has no figure");
            return;
        };
        let old_race = figure.race;
        assert_ne!(old_race, target_race, "the pair must change the row's race");
        world.insert(3, figure);
        sf_scriptapi::figures::change_unit(&mut world, 3, unit, false);
        let f = world.figure(3).expect("the figure stays");
        assert_eq!(f.unit_id, unit, "npc {npc}: the unit is the script's");
        assert_eq!(
            f.race, old_race,
            "npc {npc} -> unit {unit}: the rebuild writes no +0x1A, the race stays (RTS-01-127)"
        );
    }
}

/// 0xFDB -> 0x00700C45: the figure becomes the unit - its row's scaling included, so a changed
/// unit also changes size (`ChangeUnit` of a goblin into a bigger unit).
#[test]
fn a_changed_unit_takes_the_units_scale() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some(units) = common::unit_catalog(&install) else {
        eprintln!("skipped: no unit table");
        return;
    };
    // Two units of the table with different scaling.
    let mut pair = None;
    for a in units.unit_ids() {
        for b in units.unit_ids() {
            let (Some(ua), Some(ub)) = (units.unit(a), units.unit(b)) else {
                continue;
            };
            if ua.scaling != ub.scaling {
                pair = Some((a, ua.scaling, b, ub.scaling));
                break;
            }
        }
        if pair.is_some() {
            break;
        }
    }
    let Some((unit_a, scale_a, unit_b, scale_b)) = pair else {
        eprintln!("skipped: the table has no two units of different scale");
        return;
    };
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.units = Some(units.clone());
    let Some(figure) = units.build_figure(unit_a, Cell::new(10, 10), 0, 7) else {
        eprintln!("skipped: unit {unit_a} has no figure");
        return;
    };
    world.insert(3, figure);
    assert_eq!(world.figure(3).unwrap().scale, scale_a);
    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(&world));
    action(
        &mut api,
        "_NPC_7",
        7,
        &format!("ChangeUnit{{NpcId = 7, Unit = {unit_b}, ChangeLevel = FALSE}}"),
    );
    run(&mut api, &mut world, 3);
    let f = world.figure(3).expect("the figure stays");
    assert_eq!(f.unit_id, unit_b);
    assert_eq!(f.scale, scale_b, "the unit row's scaling follows the unit");
}

/// 0x008E7BC0: seen from the avatar, a live figure the battle rules call hostile inside the
/// circle. Two different owners are hostile (battle rules), and the same owner is not.
#[test]
fn an_enemy_in_the_circle_is_the_battle_relations() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some(rules) = common::battle_rules(&install) else {
        eprintln!("skipped: no battle rules");
        return;
    };
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.set_battle_rules(rules);
    let mut avatar = sf_game::Figure {
        owner: 1,
        cell: Cell::new(20, 20),
        ..sf_game::Figure::default()
    };
    avatar.job.task = 10;
    world.insert(1, avatar);
    world.insert(
        2,
        sf_game::Figure {
            owner: 2,
            cell: Cell::new(22, 20),
            ..sf_game::Figure::default()
        },
    );
    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(&world));
    api.eval(r#"m = GdsMain:CreateStateMachine("_NPC_9003", 1, 9003, 0, 0)"#)
        .unwrap();
    // The machine's own `_IDLE` is where it stands; `CreateState` returns it by name.
    api.eval(r#"a = m:CreateState(0, "_IDLE")"#).unwrap();
    api.eval(r#"b = m:CreateState(0, "b")"#).unwrap();
    api.eval(r#"t = a:CreateTransition("see", b)"#).unwrap();
    api.eval(r#"t:AddCondition(CGdsEnemyUnitInRangeCircle:new(20, 20, 5, 0, 0))"#)
        .unwrap();
    // The class's own interval is 10 ticks (SCRIPT-01-87): its first ask is at tick 11.
    run(&mut api, &mut world, 40);
    // The rule itself, apart from the pump: the avatar is found and the other owner is hostile.
    assert_eq!(world.avatar(), Some(1), "the task-10 figure is the avatar");
    assert!(sf_scriptapi::conditions::enemy_in_circle(
        &world,
        1,
        Cell::new(20, 20),
        5,
        0
    ));
    assert!(
        api.fired()
            .iter()
            .any(|f| f.npc == 9003 && f.transition == "see"),
        "the other owner's figure is an enemy: {:?}",
        api.fired()
    );
    // The same owner is not an enemy even in the circle: a second machine asks again.
    world.figure_mut(2).unwrap().owner = 1;
    api.eval(r#"m2 = GdsMain:CreateStateMachine("_NPC_9004", 1, 9004, 0, 0)"#)
        .unwrap();
    api.eval(r#"a2 = m2:CreateState(0, "_IDLE")"#).unwrap();
    api.eval(r#"b2 = m2:CreateState(0, "b")"#).unwrap();
    api.eval(r#"t2 = a2:CreateTransition("see", b2)"#).unwrap();
    api.eval(r#"t2:AddCondition(CGdsEnemyUnitInRangeCircle:new(20, 20, 5, 0, 0))"#)
        .unwrap();
    run(&mut api, &mut world, 40);
    assert!(
        !api.fired()
            .iter()
            .any(|f| f.npc == 9004 && f.transition == "see"),
        "the same owner's figure is no enemy: {:?}",
        api.fired()
    );
}

/// 0x1002: `BuildingChangeRace{X, Y, Race}` writes the race of the construction record standing
/// there, and a cell without a record answers nothing (SCRIPT-02-06).
#[test]
fn a_script_race_change_reaches_the_construction_record() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.rts.records.insert(
        1,
        sf_game::rts::BuildingRecord {
            cell: Cell::new(20, 20),
            ..sf_game::rts::BuildingRecord::default()
        },
    );
    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(&world));
    action(
        &mut api,
        "_NPC_9005",
        9005,
        "ChangeBuildingRace{X = 20, Y = 20, Race = 5}",
    );
    run(&mut api, &mut world, 3);
    assert_eq!(
        world.rts.records.get(&1).map(|r| r.race),
        Some(5),
        "the record's race is the script's"
    );
    // A cell without a record changes nothing and does not raise.
    action(
        &mut api,
        "_NPC_9006",
        9006,
        "ChangeBuildingRace{X = 30, Y = 30, Race = 7}",
    );
    run(&mut api, &mut world, 3);
    assert_eq!(world.rts.records.get(&1).map(|r| r.race), Some(5));
    assert!(api.errors().is_empty(), "{:?}", api.errors());
}

/// The weapon block the engine writes for `weapon` at a level's `WeaponFactor` (0x006F7CEE:
/// `word * factor / 100` on both damage words, every other field of the chunk-2015 row copied).
fn scaled_weapon(weapon: sf_game::figure::Weapon, factor: u16) -> sf_game::figure::Weapon {
    let scale = |v: u16| (u32::from(v) * u32::from(factor) / 100) as u16;
    sf_game::figure::Weapon {
        min_damage: scale(weapon.min_damage),
        max_damage: scale(weapon.max_damage),
        ..weapon
    }
}

/// The block a slot's item gives at `factor`, the way the creation/rebuild arm writes it
/// (0x006FF9F5 plus 0x006F7CEE); zero for a slot without a weapon row.
fn block_at(
    units: &sf_game::UnitCatalog,
    figure: &sf_game::Figure,
    slot: usize,
    factor: u16,
) -> sf_game::figure::Weapon {
    units
        .item(figure.equipment[slot])
        .and_then(|item| item.weapon)
        .map_or_else(sf_game::figure::Weapon::default, |w| {
            scaled_weapon(w, factor)
        })
}

/// 0xFDB -> 0x00700C45 -> 0x006F7CEE: a `ChangeUnit` without `ChangeLevel` keeps the figure's
/// level, and the rebuild re-arms **both** weapon blocks at that level's `WeaponFactor`
/// (0x0066F170). A level-10 figure changed into a unit whose row is another level keeps 10 and
/// carries the level-10 damage in the right and the left hand, not the row's.
#[test]
fn a_changed_unit_keeps_its_levels_weapon_factor_in_both_blocks() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some(units) = common::unit_catalog(&install) else {
        eprintln!("skipped: no unit table");
        return;
    };
    let kept_level = 10u8;
    let kept_factor = units.level_row(kept_level).weapon_factor;
    // A target row whose own figure carries both weapon blocks and whose level differs from the
    // kept one; both kept blocks must differ from the row's, or the bug would be invisible.
    let mut pick = None;
    'rows: for b in units.unit_ids() {
        let Some(fb) = units.build_figure(b, Cell::new(10, 10), 0, 7) else {
            continue;
        };
        if fb.melee.min_damage == 0 || fb.melee.max_damage == 0 {
            continue;
        }
        if fb.ranged.min_damage == 0 || fb.ranged.max_damage == 0 {
            continue;
        }
        let Some(def_b) = units.unit(b) else { continue };
        if def_b.level == kept_level {
            continue;
        }
        let kept_melee = block_at(&units, &fb, sf_game::units::MELEE_SLOT, kept_factor);
        let kept_ranged = block_at(&units, &fb, sf_game::units::RANGED_SLOT, kept_factor);
        if kept_melee == fb.melee || kept_ranged == fb.ranged {
            continue;
        }
        // A source row at the kept level, so the figure starts as a natural level-10 figure.
        for a in units.unit_ids() {
            let Some(def_a) = units.unit(a) else { continue };
            if def_a.level == kept_level && def_a.creo_id != 0 {
                let candidate = (a, b, fb.melee, fb.ranged, kept_melee, kept_ranged);
                // The acceptance's case first: the target row is level 1.
                if def_b.level == 1 {
                    pick = Some(candidate);
                    break 'rows;
                }
                pick.get_or_insert(candidate);
                break;
            }
        }
    }
    let Some((a, b, row_melee, row_ranged, kept_melee, kept_ranged)) = pick else {
        eprintln!("skipped: no two-block row at another level than {kept_level}");
        return;
    };
    println!(
        "unit {a} (level {kept_level}) -> unit {b}: kept {kept_melee:?} / {kept_ranged:?}, \
         row {row_melee:?} / {row_ranged:?}"
    );
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.units = Some(units.clone());
    let Some(figure) = units.build_figure(a, Cell::new(10, 10), 0, 7) else {
        eprintln!("skipped: unit {a} has no figure");
        return;
    };
    world.insert(3, figure);
    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(&world));
    action(
        &mut api,
        "_NPC_7",
        7,
        &format!("ChangeUnit{{NpcId = 7, Unit = {b}, ChangeLevel = FALSE}}"),
    );
    run(&mut api, &mut world, 3);
    let f = world.figure(3).expect("the figure stays");
    assert_eq!(f.unit_id, b);
    assert_eq!(f.level, kept_level, "the level is kept without ChangeLevel");
    assert_eq!(
        f.melee, kept_melee,
        "the right hand carries the kept level's WeaponFactor (row gave {row_melee:?})"
    );
    assert_eq!(
        f.ranged, kept_ranged,
        "the left hand carries the kept level's WeaponFactor (row gave {row_ranged:?})"
    );
    assert_ne!(
        kept_melee, row_melee,
        "the kept range must differ from the row's, or this test proves nothing"
    );
    assert_ne!(kept_ranged, row_ranged);
}

/// 0xFDB -> 0x00700C45 -> 0x006F7CEE, fought: a changed figure's blows carry the kept level's
/// damage. A level-20 figure changed into a level-1 unit row whose kept range lies wholly above
/// the row's, so a single blow tells the kept block from the row-scaled one the bug left.
#[test]
fn a_changed_unit_fights_with_its_kept_levels_damage() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some(units) = common::unit_catalog(&install) else {
        eprintln!("skipped: no unit table");
        return;
    };
    let kept_level = 20u8;
    let kept_factor = units.level_row(kept_level).weapon_factor;
    let mut pick = None;
    'rows: for b in units.unit_ids() {
        let Some(fb) = units.build_figure(b, Cell::new(10, 10), 0, 7) else {
            continue;
        };
        let Some(def_b) = units.unit(b) else { continue };
        if def_b.level != 1 || fb.melee.min_damage == 0 || fb.melee.max_damage == 0 {
            continue;
        }
        if fb.ranged.min_damage != 0 || fb.ranged.max_damage != 0 {
            continue;
        }
        let kept = block_at(&units, &fb, sf_game::units::MELEE_SLOT, kept_factor);
        // The kept range has to lie wholly above the row's for one blow to tell them apart.
        if kept.min_damage <= fb.melee.max_damage {
            continue;
        }
        for a in units.unit_ids() {
            let Some(def_a) = units.unit(a) else { continue };
            if def_a.level == kept_level && def_a.creo_id != 0 {
                pick = Some((a, b, fb.melee, kept));
                break 'rows;
            }
        }
    }
    let Some((a, b, row_block, kept_block)) = pick else {
        eprintln!("skipped: no level-1 row with a disjoint level-{kept_level} range");
        return;
    };
    println!("unit {a} (level {kept_level}) -> unit {b}: kept {kept_block:?}, row {row_block:?}");
    let jobs = JobTable::from_millis(&[(sf_game::JobId::HIT_TARGET, 1000)]);
    let mut world = World::new(MapGrid::flat(64), jobs);
    world.units = Some(units.clone());
    if let Some(rules) = common::battle_rules(&install) {
        world.set_battle_rules(rules);
    }
    let Some(figure) = units.build_figure(a, Cell::new(10, 10), 0, 7) else {
        eprintln!("skipped: unit {a} has no figure");
        return;
    };
    world.insert(3, figure);
    let mut dummy = sf_game::Figure {
        owner: 0,
        cell: Cell::new(11, 10),
        ..sf_game::Figure::default()
    };
    dummy.stats.life.base = 30_000;
    world.insert(4, dummy);

    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(&world));
    action(
        &mut api,
        "_NPC_7",
        7,
        &format!("ChangeUnit{{NpcId = 7, Unit = {b}, ChangeLevel = FALSE}}"),
    );
    run(&mut api, &mut world, 3);
    let f = world.figure(3).expect("the figure stays");
    assert_eq!(f.level, kept_level, "the level is kept without ChangeLevel");
    assert_eq!(
        f.melee, kept_block,
        "the changed figure carries the kept block"
    );

    // The dummy is nobody's enemy (both owner 0, race 0): the plain order is refused by the
    // attack validator (0x006F85B2), so the fixture orders the blow with the player's AttackAll
    // gate (the `all` byte of command 0xFB8, the script's `FriendlyFire`, SCRIPT-02-37).
    world.order_attack_checked(3, 4, true, false);
    let mut raws = Vec::new();
    for _ in 0..400 {
        world.step(&mut GridPlanner);
        for event in world.take_events() {
            if let sf_game::handlers::GameEvent::Swing {
                attacker: 3, raw, ..
            } = event
            {
                raws.push(raw);
            }
        }
        if raws.len() >= 3 {
            break;
        }
    }
    assert!(!raws.is_empty(), "the changed figure swings at the dummy");
    for raw in raws {
        assert!(
            (kept_block.min_damage..=kept_block.max_damage).contains(&raw),
            "a blow of {raw} is in the kept level's range {kept_block:?}"
        );
        assert!(
            raw > row_block.max_damage,
            "a blow of {raw} is above the row level's whole range {row_block:?}: the bug left \
             the block scaled there"
        );
    }
    assert!(
        world
            .figure(4)
            .is_some_and(|f| !f.has_flag(sf_game::figure::figure_flags::DEAD)),
        "the dummy survives the blows"
    );
}
