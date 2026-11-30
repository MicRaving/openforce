// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua twin of the SFSF example mod `multiple_auras`
//! (`examples/multiple_auras/multiple_auras.cpp`).
//!
//! The example registers 20 vanilla aura lines with only an end handler: when an aura's slot is
//! released, the caster's other aura lines are checked (`getSpellJobStartNode` walk +
//! `hasSpellTag(AURA_SPELL)`); only when no other aura remains is the caster's `AURA_RUNNING`
//! engine flag cleared, and the aura's effect record is ended.
//!
//! The twin: the lines are registered with an `on_end` that scans the other lines with
//! `SFSF.Toolbox.HasSpellOnIt` (the twin of the spell-list walk) and records the decision. In our
//! sim the `AURA_RUNNING` flag and the effect record are the sim's own (`stop_aura` clears
//! them), so the twin's observable contribution is the scan itself — which is what the test
//! asserts, with two of the lines on one figure.

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// examples/multiple_auras/multiple_auras.cpp: the mod's spell logic, translated to Lua (the test's
// Lua twin).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/mod.rs"]
mod common;

#[path = "sfsf_common/mod.rs"]
mod sfsf_common;

const TWIN: &str = r#"
seen = ""
-- The example's 20 lines, reduced to the two the test casts plus the rest it scans.
AURA_LINES = {44, 87, 88, 90, 91, 117, 118, 119}
for n = 1, getn(AURA_LINES) do
    SFSF.Spells.Register(AURA_LINES[n], {
        replace = 1,
        on_end = function(slot)
            local others = 0
            for i = 1, getn(AURA_LINES) do
                if AURA_LINES[i] ~= slot.line
                   and SFSF.Toolbox.HasSpellOnIt(slot.caster, AURA_LINES[i]) == 1 then
                    others = others + 1
                end
            end
            if others == 0 then
                seen = seen .. "aura-end " .. slot.line .. " last;"
            else
                seen = seen .. "aura-end " .. slot.line .. " kept " .. others .. ";"
            end
        end,
    })
end
registered = 99
"#;

use sf_game::Cell;

#[test]
fn the_multiple_auras_twin_knows_when_the_last_aura_ends() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "multiple-auras", TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    // Two of the example's lines, as rows the world can cast (0x2c Strength, 0x57 Heal aura).
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(440, 0x2c, &[]));
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(570, 0x57, &[]));
    world.insert(1, sfsf_common::unit(1, Cell::new(30, 30)));
    world.insert(2, sfsf_common::unit(2, Cell::new(31, 30)));

    eprintln!("spells type: {:?}", api.eval("return type(Spells)"));
    eprintln!("probe: {:?}", api.eval("return Spells"));
    eprintln!("marker: {:?}", api.eval("return registered"));
    eprintln!("errors: {:?}", api.errors());
    let first = sfsf_common::cast(&mut world, 440, 1, 1).expect("first aura");
    eprintln!(
        "first slot job {:?}, hook {}",
        world.handlers.spell_table.get(first).map(|s| s.job),
        world.handlers.mod_spells.has_hook()
    );
    let second = sfsf_common::cast(&mut world, 570, 1, 1).expect("second aura");
    assert_eq!(sfsf_common::seen(&mut api), "");

    // The first aura ends: the caster still carries the second, the handler sees it.
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    world.spell_done(first);
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    assert!(
        sfsf_common::seen(&mut api).contains("aura-end 44 kept 1;"),
        "one aura remains on the caster: {}",
        sfsf_common::seen(&mut api)
    );

    // The last aura ends: no other line remains, the handler says so.
    world.spell_done(second);
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    assert!(
        sfsf_common::seen(&mut api).contains("aura-end 87 last;"),
        "the last aura's end knows it is the last: {}",
        sfsf_common::seen(&mut api)
    );
}
