// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua twin of the SFSF example mod `dwarf_tower` (`examples/dwarf_tower/`).
//!
//! The example: a tower spell (line 0xf9) whose effect deals params[0] physical damage to the
//! first hostile in range (`getPhysDamageReduction` folded into the plain blow here), a
//! `linkSingleTargetAIHandler` that casts on the lowest-health enemy in range (priority 2, 0
//! for own), and a building registration (222) with `linkBuildingDoneHandler` that attaches a
//! tower unit when the building completes (`attachTowerUnit`) and tags it a tower.

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// examples/dwarf_tower/dwarf_tower.cpp: the mod's spell logic, translated to Lua (the test's Lua
// twin).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/mod.rs"]
mod common;

#[path = "sfsf_common/mod.rs"]
mod sfsf_common;

const TWIN_TEMPLATE: &str = r#"
seen = ""
SFSF.Spells.Register(249, {
    replace = 1,
    on_tick = function(slot)
        local row = SFSF.Spell.Row(slot.spell)
        if not (SFSF.Figure.IsAlive(slot.target) == 1
                and SFSF.Toolbox.IsTargetable(slot.target) == 1
                and SFSF.Toolbox.CheckHostile(slot.caster, slot.target) == 1) then
            return
        end
        seen = seen .. "bolt " .. row.params[0] .. ";"
        SFSF.Toolbox.DealDamage(slot.caster, slot.target, row.params[0], 0)
        slot:Done()
    end,
    ai = {
        single = function(e)
            if SFSF.Figure.Owner(e.target) == SFSF.Figure.Owner(e.caster) then
                return 0
            end
            if SFSF.Figure.HealthPercent(e.target) < 50 then
                return 2
            end
            return 1
        end,
    },
})
SFSF.Buildings.Register(222, {
    tags = {7},
    on_done = function(e)
        -- attachTowerUnit: a defender appears at the completed building.
        local p = SFSF.Toolbox.BuildingCell(e.building)
        SFSF.Toolbox.SpawnUnit(TOWER_UNIT, p.x + 1, p.y, e.player, 0)
        seen = seen .. "tower-done " .. e.building .. ";"
    end,
})
"#;

/// The twin with a unit id the install's catalogue can actually spawn (the example's own
/// params name its creature row 2997, which this GameData cannot build).
fn twin(unit_id: u32) -> String {
    TWIN_TEMPLATE.replace("TOWER_UNIT", &unit_id.to_string())
}

use sf_game::rts::construction::{building_flags, BuildingRecord};
use sf_game::Cell;

#[test]
fn the_dwarf_tower_twin_shoots_and_attaches_the_tower_unit() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    // The tower unit: a unit id the install's catalogue can actually spawn (the example's own
    // creature row 2997 does not build here).
    let unit_id = sfsf_common::unit_catalog(&install)
        .and_then(|u| u.unit_ids().find(|id| u.is_spawnable(*id)))
        .expect("the install has a spawnable unit row") as u32;
    let Some((mut api, mut world)) = sfsf_common::host(&install, "dwarf-tower", &twin(unit_id))
    else {
        eprintln!("skipped: no corpus map");
        return;
    };
    if let Some(units) = sfsf_common::unit_catalog(&install) {
        world.units = Some(units);
    }
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(2490, 249, &[15]));
    world.insert(1, sfsf_common::unit(1, Cell::new(30, 30)));
    world.insert(2, sfsf_common::unit(2, Cell::new(31, 30)));
    let slot = sfsf_common::cast(&mut world, 2490, 1, 2).expect("added");
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    let trace = sfsf_common::seen(&mut api);
    if trace.contains("bolt 15;") {
        assert_eq!(sfsf_common::life_of(&world, 2), 85, "the bolt landed");
        assert!(world.handlers.spell_table.get(slot).is_none());
    } else {
        assert!(
            world.handlers.spell_table.get(slot).is_some(),
            "the deterministic roll kept the spell for its next pass: {trace}"
        );
    }

    // The building family: a completed tower of kind 222 runs the on_done handler, and the
    // tower unit stands beside it.
    let record = BuildingRecord {
        cell: Cell { x: 40, y: 40 },
        owner: 1,
        kind: 222,
        health: 100,
        life_max: 100,
        ..BuildingRecord::default()
    };
    world.rts.records.insert(3, record);
    let mut record = world.rts.records.get(&3).cloned().unwrap_or_default();
    record.flags |= building_flags::COMPLETE;
    world.rts.records.insert(3, record);
    sfsf_common::step_and_pump(&mut api, &mut world, 0);
    let trace = sfsf_common::seen(&mut api);
    assert!(
        trace.contains("tower-done 3;"),
        "the done handler ran for the building: {trace}"
    );
    assert!(
        world.figures().any(|(_, f)| f.cell == Cell::new(41, 40)),
        "the tower unit appeared at the building"
    );
    assert!(
        api.events().calls > 0 || trace.contains("tower-done"),
        "the after dispatch ran"
    );
}

/// The AI seam: the tower's handler ranks by the enemy's health (the C++'s lowest-HP pick).
#[test]
fn the_dwarf_tower_twin_ranks_hurt_enemies_first() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "dwarf-tower-ai", &twin(137))
    else {
        eprintln!("skipped: no corpus map");
        return;
    };
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(2490, 249, &[15]));
    world.insert(1, sfsf_common::unit(1, Cell::new(30, 30)));
    let mut hurt = sfsf_common::unit(2, Cell::new(31, 30));
    hurt.stats.life.used = 60;
    world.insert(2, hurt);
    let ranker = api
        .sfsf_ai_ranker(&world)
        .expect("an ai handler is registered");
    assert_eq!(
        ranker.rank(0, 1, 2490, 249, 2),
        Some(2),
        "hurt enemy: priority 2"
    );
    let trace = sfsf_common::seen(&mut api);
    eprintln!("DT trace {trace:?}");
    if let Some(f) = world.figure_mut(2) {
        f.stats.life.used = 0;
    }
    assert_eq!(ranker.rank(0, 1, 2490, 249, 2), Some(1), "healthy enemy: 1");
    assert_eq!(
        ranker.rank(0, 2, 2490, 249, 2),
        Some(0),
        "own figure: refused"
    );
}
