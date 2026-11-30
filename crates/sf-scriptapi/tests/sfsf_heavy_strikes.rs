// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua twin of the SFSF example mod `heavy_strikes` (`examples/heavy_strikes/`), and of
//! `simple_damage` and `rapid_fire` — the two are byte-identical copies of the same example
//! (checked in the census), so they run the same twin.
//!
//! The example (line 250, job 190): a mana-fed aura (tagged AURA_SPELL and
//! COMBAT_ABILITY_SPELL, re-armed every params[2] ms) whose on-hit handler (phase 4) adds
//! params[0] to a melee blow and costs params[1] mana; out of mana, the aura ends itself
//! (the C++ clears the aura flag, ends the effect record and calls setEffectDone on its own
//! slot; the twin ends the slot it finds on the attacker).

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// examples/heavy_strikes/heavy_strikes.cpp: the mod's spell logic, translated to Lua (the test's
// Lua twin).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/mod.rs"]
mod common;

#[path = "sfsf_common/mod.rs"]
mod sfsf_common;

pub const TWIN: &str = r#"
seen = ""
SFSF.Spells.Register(250, {
    tags = {1, 2},
    on_tick = function(slot)
        slot:Arm(floor((SFSF.Spell.Row(slot.spell).params[2] * 10) / 1000))
    end,
    on_hit = {
        [4] = function(e)
            if e.damage == 0 or e.damage == 32767 then
                return e.damage
            end
            if e.blow ~= "melee" then
                return e.damage
            end
            local idx = SFSF.Toolbox.GetSpellIndexOfType(e.attacker, 250, 0)
            if idx == 0 then
                return e.damage
            end
            local row = SFSF.Spell.Row(SFSF.Toolbox.SpellOfSlot(idx))
            if SFSF.Figure.Mana(e.attacker) >= row.params[1] then
                SFSF.Toolbox.SubMana(e.attacker, row.params[1])
                return e.damage + row.params[0]
            end
            seen = seen .. "aura-out;"
            SFSF.Toolbox.EndSpell(idx)
            return e.damage
        end,
    },
})
"#;

use sf_game::spells::Blow;
use sf_game::Cell;

/// One shared body for the three byte-identical examples: the blow is boosted by params[0]
/// and costs params[1] mana until the mana runs out, then the aura ends.
fn strikes_case(tag: &str, expect_line: u16) {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, tag, TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    // params: +6 damage per hit, 30 mana per hit, 2000 ms aura period.
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(2500, expect_line, &[6, 30, 2000]));
    let mut attacker = sfsf_common::unit(1, Cell::new(30, 30));
    attacker.stats.mana.base = 100;
    world.insert(1, attacker);
    world.insert(2, sfsf_common::unit(2, Cell::new(31, 30)));
    sfsf_common::cast(&mut world, 2500, 1, 1).expect("added");
    sfsf_common::step_and_pump(&mut api, &mut world, 1);

    // Three blows, three mana payments, +6 each.
    for i in 0..3 {
        let damage = sfsf_common::melee_hit(&mut world, 1, 2, 10);
        assert_eq!(damage, 16, "blow {i} boosted");
        world.deal_damage_as(1, 2, damage, false, Blow::Melee);
        sfsf_common::step_and_pump(&mut api, &mut world, 1);
    }
    assert_eq!(
        world
            .figure(1)
            .map(|f| f.stats.mana.max() - f.stats.mana.used),
        Some(10),
        "3 x 30 mana paid"
    );

    // The fourth blow cannot pay: the aura ends itself, and the blow is plain.
    let damage = sfsf_common::melee_hit(&mut world, 1, 2, 10);
    assert_eq!(damage, 10, "out of mana, no boost");
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    assert!(
        sfsf_common::seen(&mut api).contains("aura-out;"),
        "the aura ended itself"
    );
    assert!(
        world.handlers.spell_table.on_figure(1).is_empty(),
        "the slot is gone"
    );
}

#[test]
fn the_heavy_strikes_twin_boosts_until_the_mana_runs_out() {
    strikes_case("heavy-strikes", 250);
}

#[test]
fn the_simple_damage_twin_is_the_same_behaviour() {
    strikes_case("simple-damage", 250);
}

#[test]
fn the_rapid_fire_twin_is_the_same_behaviour() {
    strikes_case("rapid-fire", 250);
}

/// The tag family: the registration's tags answer `SFSF.Toolbox.HasSpellTag` the way
/// applySpellTag + hasSpellTag do in the C++.
#[test]
fn the_tags_landed_and_answer_has_spell_tag() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, _world)) = sfsf_common::host(&install, "heavy-tags", TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    let v = api
        .eval("return SFSF.Toolbox.HasSpellTag(250, 1), SFSF.Toolbox.HasSpellTag(250, 2), SFSF.Toolbox.HasSpellTag(242, 1)")
        .ok()
        .unwrap_or_default();
    let nums: Vec<f64> = v.iter().filter_map(|x| x.as_number()).collect();
    assert_eq!(
        nums,
        vec![1.0, 1.0, 0.0],
        "AURA_SPELL and COMBAT_ABILITY on 250, none on 242"
    );
}
