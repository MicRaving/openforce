// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua twin of the SFSF example mod `persistent_damage` (`examples/persistent_damage/`).
//!
//! The example's effect handler: params[0] is the initial hit, params[1] the per-tick damage,
//! params[2] the number of damage ticks, params[3] the tick interval in ms. It keeps its tick
//! count in the per-slot scratch (`SPELL_TICK_COUNT_AUX`, the twin's scratch key 1), gates every
//! tick on the target being alive, targetable and hostile, resists the initial hit
//! (`getChanceToResistSpell` vs a roll; the twin rolls its own `Events.Random`, never a sim
//! stream), provokes on aggro, re-arms `(interval*10)/1000` ticks from the first damage tick on,
//! and finishes after the last tick.
//!
//! Deviations the port records (SFSF-PORTING.md): the roll is the mod's stream, not the
//! engine's, and visuals are not bound in stage 1 (the test asserts the damage trace).

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// examples/persistent_damage/persistent_damage.cpp: the mod's spell logic, translated to Lua (the
// test's Lua twin).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/mod.rs"]
mod common;

#[path = "sfsf_common/mod.rs"]
mod sfsf_common;

const TWIN: &str = r#"
seen = ""
SFSF.Spells.Register(242, {
    on_type = function(slot)
        slot:SetX(1, 0)
    end,
    on_tick = function(slot)
        local row = SFSF.Spell.Row(slot.spell)
        local ticks_total = row.params[2]
        local interval = floor((row.params[3] * 10) / 1000)
        local ticks_passed = slot:AddX(1, 1) - 1
        local alive = SFSF.Figure.IsAlive(slot.target)
        local targetable = SFSF.Toolbox.IsTargetable(slot.target)
        local hostile = SFSF.Toolbox.CheckHostile(slot.caster, slot.target)
        if not (alive == 1 and targetable == 1 and hostile == 1) then
            return
        end
        if ticks_passed == 0 then
            local chance = SFSF.Spell.ResistChance(slot.caster, slot.target, slot.spell)
            local roll = Events.Random(100)
            seen = seen .. "roll " .. roll .. ";"
            if chance < roll then
                seen = seen .. "hit " .. row.params[0] .. ";"
                SFSF.Toolbox.DealDamage(slot.caster, slot.target, row.params[0], 1)
                slot:Aggro()
            else
                seen = seen .. "resisted;"
                slot:Aggro()
                slot:Done()
            end
        elseif ticks_passed <= ticks_total then
            seen = seen .. "dot " .. row.params[1] .. ";"
            SFSF.Toolbox.DealDamage(slot.caster, slot.target, row.params[1], 1)
            slot:Arm(interval)
        else
            seen = seen .. "done;"
            slot:Done()
        end
    end,
})
"#;

use sf_game::Cell;

#[test]
fn the_persistent_damage_twin_ticks_its_initial_hit_and_runs_out() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "persistent-damage", TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    // params: initial 10, per tick 5, 2 damage ticks, interval 1000 ms -> 10 ticks.
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(2420, 242, &[10, 5, 2, 1000]));
    world.insert(1, sfsf_common::unit(1, Cell::new(30, 30)));
    world.insert(2, sfsf_common::unit(2, Cell::new(31, 30)));

    let slot = sfsf_common::cast(&mut world, 2420, 1, 2).expect("added");
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    let trace = sfsf_common::seen(&mut api);
    let initial = if trace.contains("resisted;") { 0 } else { 10 };
    let roll_zero = trace.contains("roll 0;");
    assert_eq!(
        sfsf_common::life_of(&world, 2),
        100 - initial,
        "the initial hit landed unless the roll resisted it: {trace}"
    );
    if initial == 0 {
        assert!(
            roll_zero,
            "a resist needs the roll to be 0 against chance 0"
        );
        return;
    }

    // The next pass (the initial hit left to_do at 0), then the armed 10-tick interval.
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    assert_eq!(
        sfsf_common::life_of(&world, 2),
        100 - initial - 5,
        "the first dot tick follows on the next pass"
    );
    sfsf_common::step_and_pump(&mut api, &mut world, 10);
    assert_eq!(
        sfsf_common::life_of(&world, 2),
        100 - initial - 10,
        "the second dot tick comes 10 ticks later"
    );
    sfsf_common::step_and_pump(&mut api, &mut world, 10);
    assert_eq!(
        sfsf_common::life_of(&world, 2),
        100 - initial - 10,
        "the spell ran out after params[2] ticks"
    );
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    let trace = sfsf_common::seen(&mut api);
    assert!(
        trace.ends_with("done;"),
        "the twin finished its slot: {trace}"
    );
    assert!(
        world.handlers.spell_table.get(slot).is_none(),
        "the slot is released"
    );
    let trace = sfsf_common::seen(&mut api);
    assert!(
        trace.contains("hit 10;dot 5;dot 5;done;"),
        "the initial hit, exactly two dot ticks on the interval, then the done: {trace}"
    );
}

/// The validity gate: a dead target stops the ticks but the spell keeps its slot (the C++
/// returns without finishing; the slot runs out through its tick count).
#[test]
fn the_persistent_damage_twin_gates_on_a_valid_target() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "persistent-gate", TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(2420, 242, &[10, 5, 2, 1000]));
    world.insert(1, sfsf_common::unit(1, Cell::new(30, 30)));
    // An ally target: the hostile gate fails, no damage ever flows.
    world.insert(2, sfsf_common::unit(1, Cell::new(31, 30)));
    sfsf_common::cast(&mut world, 2420, 1, 2).expect("added");
    sfsf_common::step_and_pump(&mut api, &mut world, 3);
    assert_eq!(
        sfsf_common::seen(&mut api),
        "",
        "the gate kept every tick off an ally"
    );
    assert_eq!(sfsf_common::life_of(&world, 2), 100);
}
