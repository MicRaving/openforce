// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua twin of the SFSF example mod `shield_wall` (`examples/shield_wall/shield_wall.cpp`).
//!
//! The example's two spells: the group spell (line 0xf3) distributes the individual spell
//! (`spell_data.params[3]`, line 0xf4) to up to params[1] allies of the caster's owner in
//! radius params[0], through `addSpell`; the individual spell (line 0xf4) grants params[0]
//! armor on its first tick (params[1] ms duration), takes it back on its second, and its end
//! handler repeats the removal. The `ai_shieldwall` variant registers the same individual
//! spell with a `linkSingleTargetAIHandler` so units auto-cast it — the twin ranks the cast
//! through the brain seam.

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// examples/shield_wall/shield_wall.cpp: the mod's spell logic, translated to Lua (the test's Lua
// twin).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/mod.rs"]
mod common;

#[path = "sfsf_common/mod.rs"]
mod sfsf_common;

const TWIN: &str = r#"
seen = ""
SFSF.Spells.Register(243, {
    replace = 1,
    on_tick = function(slot)
        local row = SFSF.Spell.Row(slot.spell)
        local p = SFSF.Figure.Position(slot.caster)
        local around = SFSF.Figures.InArea(p.x, p.y, row.params[0])
        local count = row.params[1]
        for i = 1, getn(around) do
            local f = around[i]
            if count > 0
               and SFSF.Figure.Owner(f) == SFSF.Figure.Owner(slot.caster)
               and SFSF.Toolbox.GetSpellIndexOfType(f, 244, 0) == 0 then
                SFSF.Toolbox.AddSpellToFigure(row.params[3], slot.caster, f)
                count = count - 1
            end
        end
        slot:Done()
    end,
    ai = { single = function(e) return 80 end },
})
SFSF.Spells.Register(244, {
    replace = 1,
    on_type = function(slot)
        slot:SetX(1, 0)
    end,
    on_tick = function(slot)
        local row = SFSF.Spell.Row(slot.spell)
        local t = slot:AddX(1, 1)
        if t == 1 then
            SFSF.Figure.AddArmor(slot.target, row.params[0])
            slot:Arm(floor((row.params[1] * 10) / 1000))
        else
            SFSF.Figure.SubArmor(slot.target, row.params[0])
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
fn the_shield_wall_twin_distributes_the_buff_to_the_group() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "shield-wall", TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    // Group: radius 2, 3 bearers (the caster plus two allies), individual spell 2440.
    // Individual: +4 armor, 1000 ms.
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(2430, 243, &[2, 3, 0, 2440]));
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(2440, 244, &[4, 1000]));
    world.insert(1, sfsf_common::unit(1, Cell::new(30, 30)));
    world.insert(2, sfsf_common::unit(1, Cell::new(31, 30)));
    world.insert(3, sfsf_common::unit(1, Cell::new(29, 30)));
    world.insert(4, sfsf_common::unit(2, Cell::new(30, 31)));
    let base = [
        armor_of(&world, 1),
        armor_of(&world, 2),
        armor_of(&world, 3),
        armor_of(&world, 4),
    ];
    sfsf_common::cast(&mut world, 2430, 1, 1).expect("added");
    sfsf_common::step_and_pump(&mut api, &mut world, 2);
    // The group spell distributed the individual one to the two allies (not the enemy), and
    // their first ticks granted the armor.
    assert_eq!(armor_of(&world, 1), base[0] + 4, "the caster");
    assert_eq!(armor_of(&world, 2), base[1] + 4, "ally 1");
    assert_eq!(armor_of(&world, 3), base[2] + 4, "ally 2");
    assert_eq!(armor_of(&world, 4), base[3], "the enemy gets nothing");

    // The individual spell's second tick takes the armor back and ends it.
    sfsf_common::step_and_pump(&mut api, &mut world, 10);
    assert_eq!(armor_of(&world, 1), base[0], "the caster back to base");
    assert_eq!(armor_of(&world, 2), base[1]);
    assert_eq!(armor_of(&world, 3), base[2]);
    assert!(
        world.handlers.spell_table.on_figure(2).is_empty(),
        "the individual slots are done"
    );
}

/// The AI seam: the group spell's `ai.single` handler ranks its cast (80 = the C++'s cast
/// priority), through the ranker the host installs on a brain.
#[test]
fn the_shield_wall_twin_ranks_its_cast_through_the_ai_seam() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((api, world)) = sfsf_common::host(&install, "shield-wall-ai", TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    let ranker = api
        .sfsf_ai_ranker(&world)
        .expect("an ai handler is registered");
    assert_eq!(
        ranker.rank(0, 1, 2430, 243, 2),
        Some(80),
        "the cast priority"
    );
}
