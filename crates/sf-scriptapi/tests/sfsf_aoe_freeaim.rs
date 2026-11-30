// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua twin of the SFSF example mod `aoe_freeaim` (`examples/aoe_freeaim/`).
//!
//! The example (line 0xf8, job 0xaf — the "plasmaball" universal shieldwall): tick 0 grants
//! params[2] armor to the caster and up to params[1] allies of the caster's owner in radius
//! params[0], tick 1 (after params[3] ms) takes the same amounts back and ends the spell; the
//! end handler repeats the removal.
//!
//! Port deviation (SFSF-PORTING): the C++ distributes a sub-spell per ally and keeps one
//! instance per figure with `getSpellIndexOfType`; the twin grants and revokes the armor
//! directly from the one slot, same sums, one slot.

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// examples/aoe_freeaim/aoe_freeaim.cpp: the mod's spell logic, translated to Lua (the test's Lua
// twin).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/mod.rs"]
mod common;

#[path = "sfsf_common/mod.rs"]
mod sfsf_common;

const TWIN: &str = r#"
seen = ""
SFSF.Spells.Register(248, {
    on_type = function(slot)
        slot:SetX(1, 0)
    end,
    on_tick = function(slot)
        local row = SFSF.Spell.Row(slot.spell)
        local p = SFSF.Figure.Position(slot.caster)
        local cx, cy = p.x, p.y
        local t = slot:AddX(1, 1)
        if t == 1 then
            SFSF.Figure.AddArmor(slot.caster, row.params[2])
            local around = SFSF.Figures.InArea(cx, cy, row.params[0])
            local count = row.params[1]
            for i = 1, getn(around) do
                local f = around[i]
                if f ~= slot.caster
                   and count > 0
                   and SFSF.Figure.Owner(f) == SFSF.Figure.Owner(slot.caster) then
                    SFSF.Figure.AddArmor(f, row.params[2])
                    count = count - 1
                end
            end
            seen = seen .. "grant;"
            slot:Arm(floor((row.params[3] * 10) / 1000))
        else
            SFSF.Figure.SubArmor(slot.caster, row.params[2])
            local around = SFSF.Figures.InArea(cx, cy, row.params[0])
            for i = 1, getn(around) do
                local f = around[i]
                if SFSF.Figure.Owner(f) == SFSF.Figure.Owner(slot.caster) then
                    SFSF.Figure.SubArmor(f, row.params[2])
                end
            end
            seen = seen .. "revoke;"
            slot:Done()
        end
    end,
})
"#;

use sf_game::Cell;

fn armor_of(world: &sf_game::World, figure: u16) -> u16 {
    world
        .figure(figure)
        .map(|f| f.stats.armor.base)
        .unwrap_or(0)
}

#[test]
fn the_aoe_freeaim_twin_grants_armor_to_the_group_and_takes_it_back() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "aoe-freeaim", TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    // params: radius 2, 2 allies, +5 armor, 1000 ms (10 ticks).
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(2480, 248, &[2, 2, 5, 1000]));
    world.insert(1, sfsf_common::unit(1, Cell::new(30, 30)));
    world.insert(2, sfsf_common::unit(1, Cell::new(31, 30)));
    world.insert(3, sfsf_common::unit(1, Cell::new(29, 30)));
    world.insert(4, sfsf_common::unit(1, Cell::new(40, 40)));
    let base = (
        armor_of(&world, 1),
        armor_of(&world, 2),
        armor_of(&world, 3),
    );
    let slot = sfsf_common::cast(&mut world, 2480, 1, 1).expect("added");
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    // The drain applied the grants.
    sfsf_common::step_and_pump(&mut api, &mut world, 0);
    assert!(sfsf_common::seen(&mut api).contains("grant;"));
    assert_eq!(armor_of(&world, 1), base.0 + 5, "the caster");
    assert_eq!(armor_of(&world, 2), base.1 + 5, "ally 1");
    assert_eq!(armor_of(&world, 3), base.2 + 5, "ally 2");
    assert_eq!(armor_of(&world, 4), 0, "the far figure gets nothing");

    // Tick 2 revokes and ends.
    sfsf_common::step_and_pump(&mut api, &mut world, 10);
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    assert!(sfsf_common::seen(&mut api).contains("revoke;"));
    assert_eq!(armor_of(&world, 1), base.0, "the caster's armor is back");
    assert_eq!(armor_of(&world, 2), base.1);
    assert_eq!(armor_of(&world, 3), base.2);
    assert!(world.handlers.spell_table.get(slot).is_none(), "ended");
}
