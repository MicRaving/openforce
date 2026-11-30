// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua twin of the SFSF example mod `template` (`examples/template/spellforce_template.cpp`).
//!
//! The example registers line 242 with a type handler that only assigns its job, an effect
//! handler that finishes the slot on its first run, and an end handler that releases it. The
//! twin: the job assignment is the registration itself, `on_tick` finishes the slot, `on_end`
//! runs at the release. What the test asserts: the slot enters a mod job, the first pass ends
//! it, and the end handler ran before the release.

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// examples/template/spellforce_template.cpp: the mod's spell logic, translated to Lua (the test's
// Lua twin).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/mod.rs"]
mod common;

#[path = "sfsf_common/mod.rs"]
mod sfsf_common;

const TWIN: &str = r#"
seen = ""
SFSF.Spells.Register(242, {
    on_tick = function(slot)
        seen = seen .. "tick " .. slot.spell .. " " .. slot.line .. ";"
        slot:Done()
    end,
    on_end = function(slot)
        seen = seen .. "end;"
    end,
})
"#;

#[test]
fn the_template_twin_ends_its_slot_on_the_first_pass() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "template", TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(2420, 242, &[]));
    world.insert(1, sfsf_common::unit(1, sf_game::Cell::new(30, 30)));
    world.insert(2, sfsf_common::unit(2, sf_game::Cell::new(31, 30)));

    let slot = sfsf_common::cast(&mut world, 2420, 1, 2).expect("the spell was added");
    // A registered line runs a mod job, above every vanilla one.
    assert!(
        sf_game::spells::modjobs::ModJobs::is_mod(
            world
                .handlers
                .spell_table
                .get(slot)
                .map(|s| s.job)
                .unwrap_or(0)
        ),
        "the slot carries a mod job"
    );
    assert_eq!(sfsf_common::seen(&mut api), "", "nothing ran before a pass");

    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    assert_eq!(
        sfsf_common::seen(&mut api),
        "tick 2420 242;end;",
        "the effect handler ran, then the end handler at the release"
    );
    assert!(
        world.handlers.spell_table.get(slot).is_none(),
        "slot:Done() released the slot"
    );
}
