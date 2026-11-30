// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua twin of the SFSF example mod `iceblade` (`examples/iceblade/iceblade.cpp`).
//!
//! The example (line 0xf7, job 0xae): a two-tick self-buff whose on-hit handler (phase 4)
//! splits a melee blow — params[0] percent of it goes out as ice damage of its own (through
//! `dealDamage`, reduced by the target's frost resistance), and the handler returns the
//! reduced physical remainder. The twin self-gates the way the C++ does: no slot of the line
//! on the attacker, no conversion (`getSpellIndexOfType` was the C++'s own gate; the engine
//! flags the C++ sets and clears around the two ticks are the slot's presence here).
//!
//! Emission: the test drives the real `figure.melee_hit` before chain and applies what it
//! returns, the way `melee_swing` does.

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// examples/iceblade/iceblade.cpp: the mod's spell logic, translated to Lua (the test's Lua twin).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/mod.rs"]
mod common;

#[path = "sfsf_common/mod.rs"]
mod sfsf_common;

const TWIN: &str = r#"
seen = ""
SFSF.Spells.Register(247, {
    on_type = function(slot)
        slot:SetX(1, 0)
    end,
    on_tick = function(slot)
        local t = slot:AddX(1, 1)
        if t == 1 then
            slot:Arm(floor((SFSF.Spell.Row(slot.spell).params[1] * 10) / 1000))
        else
            slot:Done()
        end
    end,
    on_hit = {
        [4] = function(e)
            if e.damage == 0 or e.damage == 32767 then
                return e.damage
            end
            if e.blow ~= "melee" then
                return e.damage
            end
            local idx = SFSF.Toolbox.GetSpellIndexOfType(e.attacker, 247, 0)
            if idx == 0 then
                seen = seen .. "nospell;"
                return e.damage
            end
            local spell = SFSF.Toolbox.SpellOfSlot(idx)
            local row = SFSF.Spell.Row(spell)
            local frost = SFSF.Spell.ResistChance(e.attacker, e.target, spell)
            local ice = floor((e.damage * row.params[0]) / 100)
            local physical = e.damage - ice
            ice = ice - floor((ice * frost) / 100)
            seen = seen .. "ice " .. ice .. " phys " .. physical .. ";"
            SFSF.Toolbox.DealDamage(e.attacker, e.target, ice, 1)
            return physical
        end,
    },
})
"#;

use sf_game::spells::Blow;
use sf_game::Cell;

#[test]
fn the_iceblade_twin_splits_the_melee_blow_into_ice_and_physical() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "iceblade", TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    // params: 50 percent to ice, 1000 ms duration.
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(2470, 247, &[50, 1000]));
    world.insert(1, sfsf_common::unit(1, Cell::new(30, 30)));
    world.insert(2, sfsf_common::unit(2, Cell::new(31, 30)));
    let slot = sfsf_common::cast(&mut world, 2470, 1, 1).expect("added");
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    assert!(
        world.handlers.spell_table.get(slot).is_some(),
        "the buff lives (armed for params[1])"
    );

    // A 20-point melee blow: 10 go out as ice (no frost resistance on the test units), 10
    // remain physical. The ice blow lands through the same spell path.
    let physical = sfsf_common::melee_hit(&mut world, 1, 2, 20);
    assert_eq!(physical, 10, "the physical remainder");
    world.deal_damage_as(1, 2, physical, false, Blow::Melee);
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    let trace = sfsf_common::seen(&mut api);
    assert!(
        trace.contains("ice 10 phys 10;"),
        "the split, with the frost reduction of 0: {trace}"
    );
    assert_eq!(
        sfsf_common::life_of(&world, 2),
        80,
        "the ice blow and the physical remainder both landed"
    );

    // Tick 2: the buff ends, and a later blow passes through unchanged.
    sfsf_common::step_and_pump(&mut api, &mut world, 10);
    assert!(world.handlers.spell_table.get(slot).is_none(), "expired");
    let physical = sfsf_common::melee_hit(&mut world, 1, 2, 20);
    assert_eq!(physical, 20, "no slot, no split");
    assert!(sfsf_common::seen(&mut api).contains("nospell;"));
}

/// The on-hit gate: a plain melee blow from a figure without the buff is untouched, and the
/// phase payload's `blow` keeps ranged blows out (the C++ checks the action type).
#[test]
fn the_iceblade_twin_leaves_other_blow_shapes_alone() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "iceblade-gate", TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(2470, 247, &[50, 1000]));
    world.insert(1, sfsf_common::unit(1, Cell::new(30, 30)));
    world.insert(2, sfsf_common::unit(2, Cell::new(31, 30)));
    sfsf_common::cast(&mut world, 2470, 1, 1).expect("added");
    sfsf_common::step_and_pump(&mut api, &mut world, 1);

    // Ranged: the twin returns the damage unchanged even with the buff up.
    let landed = sfsf_common::ranged_hit(&mut world, 1, 2, 15);
    assert_eq!(landed, Some(15), "ranged blows are not converted");
}
