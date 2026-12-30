// SPDX-License-Identifier: GPL-3.0-or-later
//! A mod line that borrows a vanilla spell job (`job = <id>`, SPELL-01-41), and the
//! `SFSF.Toolbox.DealDamage` flags through the Lua surface (SPELL-01-16).
//!
//! The SFSF C++ equivalent is a type handler that writes the slot's `spell_job`
//! (`examples/controlled_summons`, `sf_spelltype_handlers.cpp`); ours is the registration field.
//! Skips without the install or the corpus map, like every twin test.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

#[path = "common/mod.rs"]
mod common;

#[path = "sfsf_common/mod.rs"]
mod sfsf_common;

use sf_game::spells::SpellTarget;
use sf_game::{Cell, Figure};

/// A roll source that never resists, so the vanilla bodies' resist roll is out of the way.
struct NeverResists;

impl sf_game::handlers::RollSource for NeverResists {
    fn swing(
        &mut self,
        _: &mut sf_game::GameRng,
        _: &sf_game::handlers::SwingContext,
    ) -> sf_game::handlers::SwingRoll {
        sf_game::handlers::SwingRoll { raw: 0, hit: false }
    }
    fn resisted(&mut self, _: &mut sf_game::GameRng, _: &sf_game::handlers::ResistContext) -> bool {
        false
    }
}

fn unit(owner: u16, cell: Cell) -> Figure {
    let mut f = sfsf_common::unit(owner, cell);
    f.stats.life.base = 100;
    f
}

#[test]
fn a_borrowed_job_runs_the_vanilla_body_on_the_mod_rows() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let twin = r#"
SFSF.Spells.Register(243, { job = 1 })
"#;
    let Some((mut api, mut world)) = sfsf_common::host(&install, "jobborrow", twin) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    // The mod's own line: 20 rows, one per level, each row's Params[0] its hit damage.
    for level in 1..=20u16 {
        let mut row = sfsf_common::spell_row(9000 + level, 243, &[u32::from(level), 0, 0, 2000]);
        row.requirements[0][2] = level as u8;
        world.handlers.spells.insert_row(row);
    }
    world.handlers.rolls = Box::new(NeverResists);
    world.insert(1, unit(1, Cell::new(30, 30)));
    world.insert(2, unit(2, Cell::new(31, 30)));

    let slot = sfsf_common::cast(&mut world, 9001, 1, 2).expect("the spell was added");
    assert_eq!(
        world.handlers.spell_table.get(slot).map(|s| s.job),
        Some(1),
        "the line runs the vanilla Fire Burst job, not a mod job"
    );
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    assert_eq!(
        sfsf_common::life_of(&world, 2),
        99,
        "the Fire Burst body dealt the level-1 row's Params[0]"
    );

    // The same line's level lookup, the engine's getLeveledSpellID (0x0066DE20), over a level
    // table that gives a rank per level.
    let mut table = sf_game::experience::XpCatalog::default();
    for level in 1..=20 {
        table.insert_ability_max(level, level);
    }
    world.xp.catalog = Some(std::sync::Arc::new(table));
    assert_eq!(world.best_spell_of_line(9001, 7), Some(9007));
    assert_eq!(world.best_spell_of_line(9001, 20), Some(9020));
}

/// `SFSF.Spells.GetJob(line)` answers AddSpell's switch (0x00728D60, SPELL-01-09) for the
/// engine's own `kGdSpellLine*` constants, at the script's load, and feeds `job =` directly.
#[test]
fn get_job_reads_the_engines_switch_for_the_engines_line_constants() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let twin = r#"
seen = SFSF.Spells.GetJob(kGdSpellLinePain) .. " " .. SFSF.Spells.GetJob(kGdSpellLineThornShieldDamage)
    .. " " .. SFSF.Spells.GetJob(kGdSpellLineFreeze) .. " " .. SFSF.Spells.GetJob(242)
    .. " " .. SFSF.Spells.GetJob(65535)
SFSF.Spells.Register(243, { job = SFSF.Spells.GetJob(kGdSpellLineFireBurst) })
"#;
    let Some((mut api, mut world)) = sfsf_common::host(&install, "getjob", twin) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    assert_eq!(sfsf_common::seen(&mut api), "14 51 12 0 0");
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(9001, 243, &[4, 1, 5, 2000]));
    world.insert(1, unit(1, Cell::new(30, 30)));
    world.insert(2, unit(2, Cell::new(31, 30)));
    let slot = sfsf_common::cast(&mut world, 9001, 1, 2).expect("the spell was added");
    assert_eq!(
        world.handlers.spell_table.get(slot).map(|s| s.job),
        Some(1),
        "the line borrows Fire Burst's job by the number GetJob gave"
    );
}

#[test]
fn a_mod_line_deals_its_damage_with_the_engines_flags() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    // A ranged physical blow and a spell blow, one per run of the handler.
    let twin = r#"
runs = 0
SFSF.Spells.Register(242, {
    on_tick = function(slot)
        runs = runs + 1
        if runs == 1 then
            SFSF.Toolbox.DealDamage(slot.caster, slot.target, 10, 0, 1, 0)
        else
            SFSF.Toolbox.DealDamage(slot.caster, slot.target, 10, 1, 0, 0)
        end
        slot:Done()
    end,
})
"#;
    let Some((mut api, mut world)) = sfsf_common::host(&install, "dmgflags", twin) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    world.handlers.rolls = Box::new(NeverResists);
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(2420, 242, &[0]));
    // Steel Skin (line 0x9D) zeroes ranged blows only.
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(990, 0x9D, &[0]));
    world.insert(1, unit(1, Cell::new(30, 30)));
    world.insert(2, unit(2, Cell::new(31, 30)));
    world
        .add_spell(990, SpellTarget::figure(2), SpellTarget::figure(2))
        .expect("steel skin on the target");

    // The first run: is_ranged = 1, so Steel Skin swallows the blow.
    let _ = sfsf_common::cast(&mut world, 2420, 1, 2).expect("the spell was added");
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    assert_eq!(
        sfsf_common::life_of(&world, 2),
        100,
        "a ranged physical blow is blocked"
    );

    // The second run: is_spell = 1, so Steel Skin does not apply.
    let _ = sfsf_common::cast(&mut world, 2420, 1, 2).expect("the spell was added");
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    assert_eq!(
        sfsf_common::life_of(&world, 2),
        90,
        "a spell blow passes Steel Skin"
    );
}

#[test]
fn a_borrowed_job_id_must_be_one_the_sim_runs() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let twin = r#"
SFSF.Spells.Register(243, { job = 511 })
"#;
    let Some((_api, mut world)) = sfsf_common::host(&install, "badjob", twin) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(9001, 243, &[4, 1, 5, 2000]));
    world.insert(1, unit(1, Cell::new(30, 30)));
    world.insert(2, unit(2, Cell::new(31, 30)));
    let slot = sfsf_common::cast(&mut world, 9001, 1, 2).expect("the spell was added");
    assert_eq!(
        world.handlers.spell_table.get(slot).map(|s| s.job),
        Some(0),
        "a refused job leaves the line inert, never half-applied"
    );
}
