// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua twins of the SFSF example mods `aoe_instant` and `aoe_persistent`
//! (`examples/aoe_instant`, `examples/aoe_persistent`).
//!
//! `aoe_instant`'s effect handler: the area `params[0]` around the cast position, every figure
//! in it that is on the board, hostile and targetable takes `params[1]` after its own resist
//! roll; a living caster heals the same amount (the lifetap); a dead candidate only provokes;
//! the spell finishes after the pass. `aoe_persistent` repeats that every `params[3]` ms for
//! `params[2]` ticks, with the tick count in the per-slot scratch.
//!
//! The figure iteration is the twin of SFSF's `setupFigureIterator`/`iteratorSetArea`/
//! `getNextFigure`/`disposeFigureIterator` — one `SFSF.Figures.InArea` here.

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// examples/aoe_instant/aoe_instant.cpp, examples/aoe_persistent/aoe_persistent.cpp: the mod's
// spell logic, translated to Lua (the test's Lua twin).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/mod.rs"]
mod common;

#[path = "sfsf_common/mod.rs"]
mod sfsf_common;

const AOE_INSTANT: &str = r#"
seen = ""
SFSF.Spells.Register(242, {
    on_tick = function(slot)
        local row = SFSF.Spell.Row(slot.spell)
        local cx, cy = slot.tx, slot.ty
        if slot.target ~= 0 then
            local p = SFSF.Figure.Position(slot.target)
            cx = p.x
            cy = p.y
        end
        local around = SFSF.Figures.InArea(cx, cy, row.params[0])
        for i = 1, getn(around) do
            local t = around[i]
            if SFSF.Toolbox.CheckHostile(slot.caster, t) == 1
               and SFSF.Toolbox.IsTargetable(t) == 1 then
                local chance = SFSF.Spell.ResistChance(slot.caster, t, slot.spell)
                local roll = Events.Random(100)
                if chance < roll then
                    if SFSF.Figure.IsAlive(t) == 1 then
                        seen = seen .. "hit " .. t .. ";"
                        SFSF.Toolbox.DealDamage(slot.caster, t, row.params[1], 1)
                        if SFSF.Figure.IsAlive(slot.caster) == 1 then
                            SFSF.Toolbox.Heal(slot.caster, row.params[1])
                        end
                    else
                        seen = seen .. "aggro " .. t .. ";"
                        slot:Aggro()
                    end
                end
            end
        end
        slot:Done()
    end,
})
"#;

const AOE_PERSISTENT: &str = r#"
seen = ""
SFSF.Spells.Register(242, {
    on_type = function(slot)
        slot:SetX(1, 0)
    end,
    on_tick = function(slot)
        local row = SFSF.Spell.Row(slot.spell)
        local cx, cy = slot.tx, slot.ty
        if slot.target ~= 0 then
            local p = SFSF.Figure.Position(slot.target)
            cx = p.x
            cy = p.y
        end
        local ticks_total = row.params[2]
        local interval = floor((row.params[3] * 10) / 1000)
        local ticks_passed = slot:AddX(1, 1)
        if ticks_passed >= ticks_total then
            seen = seen .. "done;"
            slot:Done()
            return
        end
        local around = SFSF.Figures.InArea(cx, cy, row.params[0])
        for i = 1, getn(around) do
            local t = around[i]
            if SFSF.Toolbox.CheckHostile(slot.caster, t) == 1
               and SFSF.Toolbox.IsTargetable(t) == 1 then
                local chance = SFSF.Spell.ResistChance(slot.caster, t, slot.spell)
                local roll = Events.Random(100)
                if chance < roll then
                    if SFSF.Figure.IsAlive(t) == 1 then
                        seen = seen .. "pulse " .. t .. ";"
                        SFSF.Toolbox.DealDamage(slot.caster, t, row.params[1], 1)
                    else
                        seen = seen .. "aggro " .. t .. ";"
                        slot:Aggro()
                    end
                end
            end
        end
        slot:Arm(interval)
    end,
})
"#;

use sf_game::Cell;

/// `aoe_instant`: every hostile in the radius takes the blow once, the caster lifesteals, the
/// slot ends on the same pass.
#[test]
fn the_aoe_instant_twin_hits_the_area_once_and_lifesteals() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "aoe-instant", AOE_INSTANT) else {
        eprintln!("skipped: no corpus map");
        return;
    };

    // radius 2, damage 8.
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(2420, 242, &[2, 8]));
    world.insert(1, sfsf_common::unit(1, Cell::new(30, 30)));
    world.insert(2, sfsf_common::unit(2, Cell::new(31, 30)));
    world.insert(3, sfsf_common::unit(2, Cell::new(29, 30)));
    world.insert(4, sfsf_common::unit(1, Cell::new(30, 31)));
    world.insert(5, sfsf_common::unit(2, Cell::new(40, 40)));

    let slot = sfsf_common::cast(&mut world, 2420, 1, 2).expect("added");
    sfsf_common::step_and_pump(&mut api, &mut world, 1);

    let trace = sfsf_common::seen(&mut api);
    eprintln!("AOETRACE: {trace}");
    eprintln!(
        "SFSFLOG: {:?}",
        api.log()
            .iter()
            .filter(|l| l.starts_with("SFSF"))
            .collect::<Vec<_>>()
    );
    eprintln!(
        "LOADERR: {:?}",
        api.errors()
            .iter()
            .filter(|(f, _)| f.contains("twin"))
            .collect::<Vec<_>>()
    );
    assert!(
        trace.contains("hit 2;") && trace.contains("hit 3;"),
        "both enemies in the radius were hit: {trace}"
    );
    assert!(
        !trace.contains("hit 4;") && !trace.contains("hit 5;"),
        "the ally and the outside figure were not: {trace}"
    );
    // The lifetap: the caster heals 8 per enemy hit, capped at its max.
    assert_eq!(
        sfsf_common::life_of(&world, 1),
        100,
        "the caster is back at full (lifetap)"
    );
    assert_eq!(sfsf_common::life_of(&world, 2), 92, "both blows landed");
    assert_eq!(sfsf_common::life_of(&world, 3), 92);
    assert!(
        world.handlers.spell_table.get(slot).is_none(),
        "the spell finished on its first pass"
    );
}

/// `aoe_persistent`: the pulse repeats on the armed interval for params[2] ticks, then ends.
#[test]
fn the_aoe_persistent_twin_pulses_on_the_interval_and_runs_out() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "aoe-persistent", AOE_PERSISTENT)
    else {
        eprintln!("skipped: no corpus map");
        return;
    };
    // radius 2, damage 4 per pulse, interval 500 ms -> 5 ticks. The example's gate is
    // `ticks_passed < params[2]` on the *incremented* counter, so params[2] = 4 pulses three
    // times before the spell ends.
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(2420, 242, &[2, 4, 4, 500]));
    world.insert(1, sfsf_common::unit(1, Cell::new(30, 30)));
    world.insert(2, sfsf_common::unit(2, Cell::new(31, 30)));

    let slot = sfsf_common::cast(&mut world, 2420, 1, 2).expect("added");
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    eprintln!(
        "P1: {} trace {}",
        sfsf_common::life_of(&world, 2),
        sfsf_common::seen(&mut api)
    );
    assert_eq!(sfsf_common::life_of(&world, 2), 96, "pulse 1");
    sfsf_common::step_and_pump(&mut api, &mut world, 5);
    eprintln!(
        "P2: {} trace {}",
        sfsf_common::life_of(&world, 2),
        sfsf_common::seen(&mut api)
    );
    assert_eq!(
        sfsf_common::life_of(&world, 2),
        92,
        "pulse 2, 5 ticks later"
    );
    sfsf_common::step_and_pump(&mut api, &mut world, 5);
    assert_eq!(sfsf_common::life_of(&world, 2), 88, "pulse 3");
    sfsf_common::step_and_pump(&mut api, &mut world, 5);
    assert_eq!(
        sfsf_common::life_of(&world, 2),
        88,
        "the spell ran out: no fourth pulse"
    );
    let trace = sfsf_common::seen(&mut api);
    eprintln!("PTRACE: {trace}");
    assert!(trace.ends_with("done;"), "the twin finished: {trace}");
    assert!(world.handlers.spell_table.get(slot).is_none());
    assert_eq!(
        trace.matches("pulse 2;").count(),
        3,
        "exactly three pulses: {trace}"
    );
}
