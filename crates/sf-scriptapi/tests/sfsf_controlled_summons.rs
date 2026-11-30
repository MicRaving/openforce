// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua twin of the SFSF example mod `controlled_summons`
//! (`examples/controlled_summons/controlled_summons.cpp`).
//!
//! The example replaces the effect handler of the vanilla summon line 20 (job 0x17):
//! `params[0]` the upkeep interval in ms, `params[1]` the upkeep mana cost, `params[2]` the
//! summoned creature's unit id. Tick 0 summons a creature of that unit next to the caster,
//! attaches the spell to it and arms the interval. Every later tick pays `params[1]` mana while
//! the caster has it; when the mana runs out, the summon takes the 0x7FFF kill blow and the
//! spell ends.
//!
//! Port deviations (SFSF-PORTING.md): the summon's figure is kept in the slot scratch (key 2)
//! instead of the spell's target fields, and the "attach the spell to the summon" step is the
//! slot itself remaining anchored to the upkeep loop.

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// examples/controlled_summons/controlled_summons.cpp: the mod's spell logic, translated to Lua
// (the test's Lua twin).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/mod.rs"]
mod common;

#[path = "sfsf_common/mod.rs"]
mod sfsf_common;

const TWIN: &str = r#"
seen = ""
SFSF.Spells.Register(20, {
    replace = 1,
    on_tick = function(slot)
        local row = SFSF.Spell.Row(slot.spell)
        local interval = floor((row.params[0] * 10) / 1000)
        local summon = slot:GetX(2)
        if summon == 0 then
            -- tick 0: summon next to the master, keep the figure in the scratch, arm upkeep.
            local p = SFSF.Figure.Position(slot.caster)
            SFSF.Toolbox.SpawnUnit(row.params[2], p.x + 1, p.y, SFSF.Figure.Owner(slot.caster), 2)
            seen = seen .. "summoned;"
            slot:Arm(interval)
            return
        end
        local master = slot.caster
        if SFSF.Figure.Mana(master) >= row.params[1] then
            SFSF.Toolbox.SubMana(master, row.params[1])
            slot:Arm(interval)
        else
            seen = seen .. "out-of-mana;"
            SFSF.Toolbox.DealDamage(0, summon, 32767, 1)
            slot:Done()
        end
    end,
})
"#;

use sf_game::Cell;

#[test]
fn the_controlled_summons_twin_pays_upkeep_and_kills_on_empty_mana() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "controlled-summons", TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    if let Some(units) = sfsf_common::unit_catalog(&install) {
        world.units = Some(units);
    }
    // params: upkeep interval 1000 ms (10 ticks), cost 50 mana, creature unit id — a row the
    // catalogue can actually build (the example's params[2] is its own creature row id).
    // A row the catalogue can build and that is not UNKILLABLE (creature flags bit 1), so the
    // out-of-mana kill blow can land.
    let unit_id = world
        .units
        .as_ref()
        .and_then(|u| {
            u.unit_ids()
                .find(|id| u.is_spawnable(*id) && u.unit(*id).is_some_and(|d| d.flags & 2 == 0))
        })
        .expect("the install has a killable spawnable unit row");
    world.handlers.spells.insert_row(sfsf_common::spell_row(
        2420,
        20,
        &[1000, 50, u32::from(unit_id)],
    ));
    let mut master = sfsf_common::unit(1, Cell::new(30, 30));
    master.stats.mana.base = 1000;
    world.insert(1, master);

    let slot = sfsf_common::cast(&mut world, 2420, 1, 1).expect("added");
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    assert!(
        sfsf_common::seen(&mut api).contains("summoned;"),
        "tick 0 summoned"
    );
    // The summon stands next to the master and the slot keeps its figure in the scratch.
    let summon = world
        .mod_slot_xdata(slot)
        .iter()
        .find(|(k, _)| *k == 2)
        .map(|(_, v)| *v as u16)
        .unwrap_or(0);

    assert_ne!(summon, 0, "the summon's figure is in the scratch");
    assert!(
        world.figure(summon).is_some(),
        "the creature appeared on the board"
    );
    assert_eq!(
        world.figure(summon).map(|f| f.owner),
        Some(1),
        "it serves the caster"
    );

    // Upkeep pays 50 per 10 ticks while the master has mana.
    sfsf_common::step_and_pump(&mut api, &mut world, 10);
    let mana_after_one = world
        .figure(1)
        .map(|f| f.stats.mana.max() - f.stats.mana.used);
    assert_eq!(mana_after_one, Some(950), "one upkeep payment");

    // Drain the master below the cost: the next upkeep kills the summon.
    if let Some(f) = world.figure_mut(1) {
        f.stats.mana.used = f.stats.mana.max() - 10;
    }
    sfsf_common::step_and_pump(&mut api, &mut world, 10);
    let trace = sfsf_common::seen(&mut api);
    assert!(
        trace.contains("out-of-mana;"),
        "the upkeep ran out: {trace}"
    );
    assert!(
        world
            .figure(summon)
            .is_none_or(|f| f.has_flag(sf_game::figure::figure_flags::DEAD)),
        "the 0x7FFF blow killed the summon"
    );
    assert!(
        world.handlers.spell_table.get(slot).is_none(),
        "the spell finished"
    );
}
