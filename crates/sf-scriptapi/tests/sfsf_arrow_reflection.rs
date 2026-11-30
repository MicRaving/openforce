// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua twin of the SFSF example mod `arrow_reflection`
//! (`examples/arrow_reflection/arrow_reflection.cpp`).
//!
//! The example (line 0xf8, job 0xaf, on-hit phase 2, tag TARGET_ONHIT_SPELL): a two-tick
//! self-buff on the protected figure; when a RANGED blow lands on it, the blow is negated
//! (the handler returns 0) and a projectile carries the full damage back to the attacker.
//!
//! Port deviation (SFSF-PORTING): the twin deals the reflection through
//! `SFSF.Toolbox.DealDamage` directly — the C++ spawns a flight-time-delayed projectile
//! effect; ours lands in the same tick's drain, the sum and the outcome are the same.

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// examples/arrow_reflection/arrow_reflection.cpp: the mod's spell logic, translated to Lua (the
// test's Lua twin).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/mod.rs"]
mod common;

#[path = "sfsf_common/mod.rs"]
mod sfsf_common;

const TWIN: &str = r#"
seen = ""
SFSF.Spells.Register(248, {
    tags = {3},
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
        [2] = function(e)
            if e.blow ~= "ranged" then
                return e.damage
            end
            if e.damage == 0 or e.damage == 32767 then
                return e.damage
            end
            local idx = SFSF.Toolbox.GetSpellIndexOfType(e.target, 248, 0)
            if idx == 0 then
                seen = seen .. "unprotected;"
                return e.damage
            end
            seen = seen .. "reflect " .. e.damage .. ";"
            SFSF.Toolbox.DealDamage(e.target, e.attacker, e.damage, 1)
            return 0
        end,
    },
})
"#;

use sf_game::spells::Blow;
use sf_game::Cell;

#[test]
fn the_arrow_reflection_twin_negates_the_ranged_blow_and_returns_it() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "arrow-reflection", TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    // params[1]: 1000 ms duration.
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(2480, 248, &[0, 1000]));
    world.insert(1, sfsf_common::unit(1, Cell::new(30, 30)));
    world.insert(2, sfsf_common::unit(2, Cell::new(31, 30)));
    sfsf_common::cast(&mut world, 2480, 2, 2).expect("the defender has the buff");
    sfsf_common::step_and_pump(&mut api, &mut world, 1);

    // A 12-point ranged blow on the protected figure: negated, reflected.
    eprintln!(
        "ARROW log: {:?}",
        api.log()
            .iter()
            .filter(|l| l.contains("Events") || l.contains("SFSF"))
            .collect::<Vec<_>>()
    );
    let landed = sfsf_common::ranged_hit(&mut world, 1, 2, 12);
    assert_eq!(landed, Some(0), "the blow was negated");
    world.deal_damage_as(1, 2, landed.unwrap_or(0), false, Blow::Ranged);
    // The drain applies the queued reflection.
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    let trace = sfsf_common::seen(&mut api);
    assert!(trace.contains("reflect 12;"), "{trace}");
    assert_eq!(
        sfsf_common::life_of(&world, 2),
        100,
        "the defender took nothing"
    );
    assert_eq!(
        sfsf_common::life_of(&world, 1),
        88,
        "the attacker took the reflected blow"
    );

    // A melee blow is not the C++'s phase-2 ranged case: passes through.
    let damage = sfsf_common::melee_hit(&mut world, 1, 2, 12);
    assert_eq!(damage, 12, "melee is untouched");
}

/// Without the buff the ranged blow lands unchanged (the C++'s own lookup gate).
#[test]
fn the_arrow_reflection_twin_needs_the_spell_on_the_defender() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "arrow-unprotected", TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(2480, 248, &[0, 1000]));
    world.insert(1, sfsf_common::unit(1, Cell::new(30, 30)));
    world.insert(2, sfsf_common::unit(2, Cell::new(31, 30)));
    // One pump adopts the registrations into the before masks.
    sfsf_common::step_and_pump(&mut api, &mut world, 0);
    let landed = sfsf_common::ranged_hit(&mut world, 1, 2, 12);
    assert_eq!(landed, Some(12), "no buff, no reflection");
    assert!(sfsf_common::seen(&mut api).contains("unprotected;"));
}
