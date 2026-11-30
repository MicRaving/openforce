// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua twin of the SFSF example mod `interference` (`examples/interference/`).
//!
//! The example (line 0xf5, job 0xac): a defensive aura distributed to allies in radius
//! params[2] (up to params[3]), whose `linkDealDamageHandler` (the PRE phase) cuts the spell
//! damage a bearer takes by params[1] percent, with a `linkSingleTargetAIHandler` ranking the
//! cast. The twin uses the `damage.phase` before chain for the reduction (the C++'s
//! deal-damage PRE phase) and the AI seam for the rank.

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// examples/interference/interference.cpp: the mod's spell logic, translated to Lua (the test's Lua
// twin).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/mod.rs"]
mod common;

#[path = "sfsf_common/mod.rs"]
mod sfsf_common;

const TWIN: &str = r#"
seen = ""
SFSF.Spells.Register(245, {
    replace = 1,
    on_type = function(slot)
        slot:SetX(1, 0)
    end,
    on_tick = function(slot)
        local row = SFSF.Spell.Row(slot.spell)
        local p = SFSF.Figure.Position(slot.caster)
        local around = SFSF.Figures.InArea(p.x, p.y, row.params[2])
        local count = row.params[3]
        for i = 1, getn(around) do
            local f = around[i]
            if count > 0
               and SFSF.Figure.Owner(f) == SFSF.Figure.Owner(slot.caster)
               and SFSF.Toolbox.GetSpellIndexOfType(f, 245, 0) == 0 then
                SFSF.Toolbox.AddSpellToFigure(slot.spell, slot.caster, f)
                count = count - 1
            end
        end
        slot:Arm(floor((row.params[0] * 10) / 1000))
    end,
    on_damage = function(e)
        local idx = SFSF.Toolbox.GetSpellIndexOfType(e.target, 245, 0)
        if idx == 0 then
            return e.amount
        end
        local row = SFSF.Spell.Row(SFSF.Toolbox.SpellOfSlot(idx))
        local cut = floor((e.amount * row.params[1]) / 100)
        seen = seen .. "cut " .. cut .. ";"
        return e.amount - cut
    end,
    ai = { single = function(e) return 60 end },
})
"#;

use sf_game::spells::Blow;
use sf_game::Cell;

/// A direct spell blow, with the step world set (the `damage.phase` chain's reads).
fn spell_damage(world: &mut World, source: u16, target: u16, amount: u16) {
    let _guard = sf_game::script_events::set_step_world(world);
    world.deal_damage_as(source, target, amount, false, Blow::Spell);
}

use sf_game::World;

#[test]
fn the_interference_twin_cuts_the_spell_damage_a_bearer_takes() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "interference", TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    // params: interval 1000 ms, 40 percent cut, radius 2, 2 allies.
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(2450, 245, &[1000, 40, 2, 2]));
    world.insert(1, sfsf_common::unit(1, Cell::new(30, 30)));
    world.insert(2, sfsf_common::unit(1, Cell::new(31, 30)));
    world.insert(3, sfsf_common::unit(1, Cell::new(29, 30)));
    world.insert(4, sfsf_common::unit(2, Cell::new(30, 31)));

    // The caster casts on itself: the bearer. A 20-point spell blow is cut by 40 percent.
    sfsf_common::cast(&mut world, 2450, 2, 2).expect("added");
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    spell_damage(&mut world, 1, 2, 20);
    assert_eq!(sfsf_common::life_of(&world, 2), 88, "20 cut to 12");

    // The aura distributed to the ally, whose blows are cut the same way; the enemy outside
    // takes the full blow.
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    spell_damage(&mut world, 4, 3, 20);
    assert_eq!(
        sfsf_common::life_of(&world, 3),
        88,
        "the ally is a bearer too"
    );
    spell_damage(&mut world, 1, 4, 20);
    assert_eq!(
        sfsf_common::life_of(&world, 4),
        80,
        "the enemy takes it all"
    );
    assert!(sfsf_common::seen(&mut api).contains("cut 8;"));
}

/// The AI seam: the interference handler ranks its cast (the C++'s priority return).
#[test]
fn the_interference_twin_ranks_its_cast_through_the_ai_seam() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((api, world)) = sfsf_common::host(&install, "interference-ai", TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    let ranker = api
        .sfsf_ai_ranker(&world)
        .expect("an ai handler is registered");
    assert_eq!(ranker.rank(0, 1, 2450, 245, 2), Some(60));
}
