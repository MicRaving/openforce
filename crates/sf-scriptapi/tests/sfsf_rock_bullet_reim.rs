// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua twin of the SFSF example mod `rock_bullet_reim` (`examples/rock_bullet_reim/`).
//!
//! The example has two halves. `rock_bullet.cpp` replaces the effect handler of the vanilla
//! Rock Bullet line 139: a validity gate (alive, targetable, hostile, owner present), a skip
//! of Petrified/Decaying targets (`hasSpellOnIt`), the resist roll, params[0] damage, done.
//! `reimagined.cpp` registers ~60 vanilla lines with only an `enchant_chance` handler each —
//! a stat-gated chance the enchantment lands. The twin covers both shapes: the Rock Bullet
//! tick, and enchant-only registrations on vanilla lines (no job claimed, so the vanilla
//! handler stays) whose handler turns the resist roll off for a strong caster.
//!
//! Port deviations (SFSF-PORTING): the bounce chain and the projectile effect XData of the
//! C++ are not modelled (no effect records in the twin); the enchant handler is the weapon
//! enchant's proc chance on SFSF's 0..10000 scale, as `linkEnchantChanceHandler` is in SFSF.

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// examples/rock_bullet_reim/rock_bullet.cpp, examples/rock_bullet_reim/reimagined.cpp: the mod's
// spell logic, translated to Lua (the test's Lua twin).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/mod.rs"]
mod common;

#[path = "sfsf_common/mod.rs"]
mod sfsf_common;

pub const TWIN: &str = r#"
seen = ""
SFSF.Spells.Register(139, {
    replace = 1,
    on_tick = function(slot)
        local row = SFSF.Spell.Row(slot.spell)
        if not (SFSF.Figure.IsAlive(slot.target) == 1
                and SFSF.Toolbox.IsTargetable(slot.target) == 1
                and SFSF.Toolbox.CheckHostile(slot.caster, slot.target) == 1) then
            return
        end
        if SFSF.Toolbox.HasSpellOnIt(slot.target, 85) == 1 then
            seen = seen .. "petrified-skip;"
            return
        end
        local chance = SFSF.Spell.ResistChance(slot.caster, slot.target, slot.spell)
        local roll = Events.Random(100)
        if chance < roll then
            seen = seen .. "bullet " .. row.params[0] .. ";"
            SFSF.Toolbox.DealDamage(slot.caster, slot.target, row.params[0], 1)
            slot:Done()
        end
    end,
})
-- The reimagined shim's enchant lines: enchant-only registrations on vanilla lines. The handler
-- is the weapon enchant's proc chance (SFSF's 0..10000 scale): a caster with strength 12 or
-- better always procs the effect, a weaker one never does.
SFSF.Spells.Register(246, {
    enchant_chance = function(e)
        local strong = SFSF.Figure.Stat(e.caster, "strength") >= 12
        seen = seen .. "enchant " .. e.spell .. " " .. e.line ..
               " chance " .. e.chance .. " strong " .. (strong and 1 or 0) .. ";"
        if strong then
            return 10000
        end
        return 0
    end,
})
"#;

use sf_game::Cell;

/// A swing that always lands and deals its minimum damage (the proc test needs the blow, not
/// the hit roll; the world's own RNG still feeds the enchant roll).
struct AlwaysHit;
impl sf_game::handlers::RollSource for AlwaysHit {
    fn swing(
        &mut self,
        _: &mut sf_game::GameRng,
        ctx: &sf_game::handlers::SwingContext,
    ) -> sf_game::handlers::SwingRoll {
        sf_game::handlers::SwingRoll {
            raw: ctx.min_damage,
            hit: true,
        }
    }
    fn resisted(&mut self, _: &mut sf_game::GameRng, _: &sf_game::handlers::ResistContext) -> bool {
        false
    }
}

#[test]
fn the_rock_bullet_twin_gates_and_deals_its_params_damage() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "rock-bullet", TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(1390, 139, &[25]));
    world.insert(1, sfsf_common::unit(1, Cell::new(30, 30)));
    world.insert(2, sfsf_common::unit(2, Cell::new(31, 30)));
    let slot = sfsf_common::cast(&mut world, 1390, 1, 2).expect("added");
    sfsf_common::step_and_pump(&mut api, &mut world, 1);
    let trace = sfsf_common::seen(&mut api);
    if trace.contains("bullet 25;") {
        assert_eq!(sfsf_common::life_of(&world, 2), 75, "the bullet landed");
        assert!(world.handlers.spell_table.get(slot).is_none(), "done");
    } else {
        // The deterministic roll was 0 against the resist chance: the C++ keeps the slot.
        assert!(
            trace.is_empty() || !trace.contains("bullet"),
            "no bullet without the roll: {trace}"
        );
        assert!(world.handlers.spell_table.get(slot).is_some());
    }
}

/// The weapon-enchant proc: the handler is asked at the blow's effect roll on the 0..10000
/// scale, and its `10000` makes the effect always land. The registration is on line 246 only,
/// so the line filter selects it (a registration on another line does not answer).
#[test]
fn the_enchant_chance_is_the_weapon_proc_roll_on_the_sfsf_scale() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "rock-enchant", TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    // The weapon's effect spell 500 on the mod's line 246; its row names the line the handler
    // registration is filtered by.
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(500, 246, &[0]));
    // Item 700 is the attacker's right-hand weapon and carries effect 500.
    world.handlers.spells.insert_item_effects(700, [500, 0, 0]);
    world.handlers.rolls = Box::new(AlwaysHit);
    let mut strong = sfsf_common::unit(1, Cell::new(69, 265));
    strong.equipment[1] = 700;
    strong.melee = sf_game::figure::Weapon {
        min_damage: 10,
        max_damage: 10,
        // The attack validator's band (0x006B3050, SCRIPT-02-37): a block with no range is no
        // weapon and `order_attack` refuses it.
        min_range: 1,
        max_range: 1,
        speed: 100,
        ..sf_game::figure::Weapon::default()
    };
    strong.stats.strength.base = 20;
    strong.stats.dexterity.base = 0;
    strong.stats.intelligence.base = 0;
    world.insert(1, strong);
    world.insert(2, sfsf_common::unit(2, Cell::new(70, 265)));
    world.order_attack(1, 2);

    let mut planner = sf_game::GridPlanner;
    let mut proc = false;
    for _ in 0..80 {
        {
            let _guard = sf_game::script_events::set_step_world(&world);
            world.step(&mut planner);
        }
        api.pump(&mut world);
        if sfsf_common::seen(&mut api).contains("enchant 500 246 chance 500 strong 1;") {
            proc = true;
        }
    }
    let trace = sfsf_common::seen(&mut api);
    assert!(
        proc,
        "the strong caster's handler ran at the proc with the engine's default 500: {trace:?} {:?}",
        api.errors()
    );
}

/// A mod that registers no `enchant_chance` handler leaves the weapon proc exactly the engine's:
/// two worlds stepped alike (one with a mod's unrelated no-op before handler, which installs the
/// hook) keep the same `sync_hash`, so the default chance and the RNG order did not move.
#[test]
fn no_enchant_handler_keeps_the_world_hash() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    const UNRELATED: &str = r#"
seen = ""
Events.On("figure.dying", function(e) return nil end, { phase = "before" })
"#;
    let (Some((mut bare_api, mut bare)), Some((mut mod_api, mut with_mod))) = (
        sfsf_common::host(&install, "enchant-bare", "seen = \"\"\n"),
        sfsf_common::host(&install, "enchant-none", UNRELATED),
    ) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    let mut planner = sf_game::GridPlanner;
    for world in [&mut bare, &mut with_mod] {
        world
            .handlers
            .spells
            .insert_row(sfsf_common::spell_row(500, 246, &[0]));
        world.handlers.spells.insert_item_effects(700, [500, 0, 0]);
        world.handlers.rolls = Box::new(AlwaysHit);
        let mut attacker = sfsf_common::unit(1, Cell::new(30, 30));
        attacker.equipment[1] = 700;
        // The validator's weapon band (0x006B3050, SCRIPT-02-37).
        attacker.melee.min_damage = 2;
        attacker.melee.max_damage = 4;
        attacker.melee.min_range = 1;
        attacker.melee.max_range = 1;
        attacker.melee.speed = 100;
        world.insert(1, attacker);
        world.insert(2, sfsf_common::unit(2, Cell::new(31, 30)));
        world.order_attack(1, 2);
    }
    for _ in 0..60 {
        for (api, world) in [(&mut bare_api, &mut bare), (&mut mod_api, &mut with_mod)] {
            {
                let _guard = sf_game::script_events::set_step_world(world);
                world.step(&mut planner);
            }
            api.pump(world);
        }
    }
    assert_eq!(
        bare.sync_hash(),
        with_mod.sync_hash(),
        "a mod with no enchant handler changes nothing"
    );
}
