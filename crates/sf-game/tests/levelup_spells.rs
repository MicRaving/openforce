// SPDX-License-Identifier: GPL-3.0-or-later
//! The combat arts a level-up grants (SPELL-01-26): the engine installs the art of every level a
//! combat ability reaches into the spell book, and each of them casts. Headless on Greyfell's
//! avatar; skips without the install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{greyfell_grid, install_root, job_table};
use sf_game::experience::XpCatalog;
use sf_game::handlers::GameEvent;
use sf_game::items::ItemCatalog;
use sf_game::loot::LootCatalog;
use sf_game::spells::{self, SpellCatalog};
use sf_game::stats::AttributeId;
use sf_game::units::UnitCatalog;
use sf_game::{Archetype, AvatarChoice, Cell, GridPlanner, StarterKit, World};

const OWNER: u16 = 1;

struct Rig {
    world: World,
    hero: u16,
    rules: ItemCatalog,
}

fn rig(archetype: Archetype) -> Option<Rig> {
    let (grid, install) = (greyfell_grid()?, install_root()?);
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let units = Arc::new(UnitCatalog::from_database(&db));
    let mut world = World::new(grid, job_table(&install));
    world.handlers.spells = SpellCatalog::from_database(&db);
    world.loot.catalog = Some(LootCatalog::from_database(&db));
    world.xp.catalog = Some(Arc::new(XpCatalog::from_database(&db)));
    let at = Cell::new(193, 285);
    let choice = AvatarChoice {
        archetype,
        spec: 1,
        ..AvatarChoice::engine_start()
    };
    let mut hero = units.build_avatar(&choice, &StarterKit::default(), at);
    hero.cell = at;
    hero.destination = at;
    hero.owner = OWNER;
    hero.job.task = sf_game::figure::KIND_AVATAR;
    hero.stats.get_mut(AttributeId::Mana).base = 1000;
    let slot = world.free_slot()?;
    world.insert(slot, hero);
    world
        .xp
        .set_abilities(OWNER, choice.ability_slots().to_vec());
    Some(Rig {
        world,
        hero: slot,
        rules: ItemCatalog::from_database(&db),
    })
}

#[test]
fn the_start_sheet_sync_grants_the_art_of_every_ability_level_the_hero_has() {
    let Some(mut r) = rig(Archetype::LightFighter) else {
        println!("skip: install absent");
        return;
    };
    // A new hero's book is empty until the start's sheet sync (the engine's 0x1F46 pass,
    // 0x00628320 -> 0x00630340 -> 0x00624630): the level-1 art of the school it was created in
    // arrives then, not at the first level-up (the owner's defect: a level-1 heavy fighter saw no
    // art in the spell book until it reached level 2).
    assert!(
        r.world.known_spell_items(OWNER).is_empty(),
        "before the sync"
    );
    assert_eq!(
        r.world.start_sheet_sync(OWNER),
        vec![3211],
        "Berserk, light combat level 1"
    );
    assert_eq!(r.world.known_spell_items(OWNER), vec![3211]);
    assert_eq!(r.world.spell_memory(OWNER, 0)[0], 3211, "and on the bar");
    assert_eq!(r.world.spellbook(r.hero), &[1588]);
    // Idempotent: the same pass again (a load, a second start step) adds nothing.
    assert!(r.world.start_sheet_sync(OWNER).is_empty());
    assert_eq!(r.world.known_spell_items(OWNER), vec![3211]);
    // Every combat school's level-1 art, by the engine's table (0x00624630).
    for (archetype, want) in [
        (Archetype::LightFighter, 3211u16),
        (Archetype::HeavyFighter, 3207),
        (Archetype::RemoteFighter, 3215),
    ] {
        let Some(mut c) = rig(archetype) else {
            return;
        };
        assert_eq!(
            c.world.start_sheet_sync(OWNER),
            vec![want],
            "{archetype:?}: its level-1 art"
        );
        assert_eq!(c.world.known_spell_items(OWNER), vec![want]);
    }
    // The magic schools have no table entry (their spells come from a kit or a scroll): the sync
    // adds nothing, and a hero created in one keeps the kit's own spell book untouched.
    for archetype in [
        Archetype::WhiteMage,
        Archetype::ElementalMage,
        Archetype::MindMage,
        Archetype::BlackMage,
    ] {
        let Some(mut m) = rig(archetype) else {
            return;
        };
        assert!(
            m.world.start_sheet_sync(OWNER).is_empty(),
            "{archetype:?}: a magic school installs no art"
        );
        assert!(m.world.known_spell_items(OWNER).is_empty());
    }
}

#[test]
fn a_level_up_adds_only_the_art_of_the_level_it_reaches() {
    let Some(mut r) = rig(Archetype::HeavyFighter) else {
        println!("skip: install absent");
        return;
    };
    // The start's sync gives War Cry (heavy 1).
    assert_eq!(r.world.start_sheet_sync(OWNER), vec![3207]);
    // Heavy combat 2 needs strength and stamina 26 (chunk 2062), so spend the level's points
    // first; the raise installs Benefaction only - War Cry is already booked.
    r.world.award_xp(OWNER, 30);
    assert!(r.world.spend_stat_point(OWNER, AttributeId::Strength));
    assert!(r.world.spend_stat_point(OWNER, AttributeId::Stamina));
    assert!(r.world.spend_ability_point(OWNER, 0));
    assert_eq!(r.world.known_spell_items(OWNER), vec![3207, 3208]);
    assert_eq!(&r.world.spell_memory(OWNER, 0)[..2], &[3207, 3208]);
    assert_eq!(
        r.world.spellbook(r.hero).len(),
        2,
        "War Cry and Benefaction"
    );
}

#[test]
fn a_level_up_installs_the_combat_art_of_the_ability_level() {
    let Some(mut r) = rig(Archetype::LightFighter) else {
        println!("skip: install absent");
        return;
    };
    // A light fighter starts with light combat 1 and its first specialisation 1. The combat art
    // of level 1 appears with the first level-up (the character sheet's sync).
    r.world.award_xp(OWNER, 30);
    let book = r.world.known_spell_items(OWNER);
    assert_eq!(book, vec![3211], "Berserk, light combat level 1");
    // The art reaches the bar with the same pass (see `learn_ability_spells`: the engine's
    // trainer notifies, its sheet sync does not; ours notifies on both, because the memorise
    // handler's own id list 0x0062F070 refuses a drag of this art - ITEM-01-12).
    assert_eq!(r.world.spell_memory(OWNER, 0)[0], 3211);
    assert_eq!(r.world.spellbook(r.hero), &[1588], "the bar shows it");
    let id = r.world.handlers.spells.spell_of_item(3211).unwrap();
    assert_eq!(id, 1588);
    assert_eq!(
        r.world
            .memorise_spell(OWNER, 0, r.hero, 3211, None, &r.rules),
        Err(sf_game::spellmemory::SpellError::Sealed),
        "an art of the sealed list cannot be dragged onto the bar"
    );
    // Training light combat to level 2 installs Blessing as well. The ability's condition
    // (chunk 2062: agility and dexterity 26 at level 2) must be met first, so spend the level's
    // attribute points.
    assert!(r.world.spend_stat_point(OWNER, AttributeId::Agility));
    assert!(r.world.spend_stat_point(OWNER, AttributeId::Dexterity));
    assert!(r.world.spend_ability_point(OWNER, 0));
    assert_eq!(r.world.known_spell_items(OWNER), vec![3211, 3212]);
    assert_eq!(
        &r.world.spell_memory(OWNER, 0)[..2],
        &[3211, 3212],
        "both arts on the bar"
    );
    assert_eq!(r.world.spellbook(r.hero), &[1588, 1589]);
    assert_eq!(r.world.xp.abilities(OWNER).unwrap()[0], [1, 0, 2]);
    // The level cap stops the second point at level 2.
    assert!(!r.world.spend_ability_point(OWNER, 0));
    // A magic-school point never installs anything: those spells come from scrolls.
    let Some(mut mage) = rig(Archetype::BlackMage) else {
        return;
    };
    mage.world.award_xp(OWNER, 30);
    assert!(mage.world.known_spell_items(OWNER).is_empty());
    assert!(mage
        .world
        .spend_stat_point(OWNER, AttributeId::Intelligence));
    assert!(mage.world.spend_stat_point(OWNER, AttributeId::Wisdom));
    assert!(mage.world.spend_ability_point(OWNER, 0));
    assert!(mage.world.known_spell_items(OWNER).is_empty());
}

#[test]
fn the_auto_set_spends_every_point_towards_the_levels_sheet() {
    let Some(mut r) = rig(Archetype::BlackMage) else {
        println!("skip: install absent");
        return;
    };
    // Level 2 pays five attribute points and one ability point.
    r.world.award_xp(OWNER, 30);
    let before = r.world.hero_progress_of(OWNER).unwrap();
    assert_eq!(before.level, 2);
    assert!(before.stat_points > 0 && before.ability_points > 0);
    let base = |w: &World, id: AttributeId| w.figure(r.hero).unwrap().stats.get(id).base;
    let sta_before = base(&r.world, AttributeId::Stamina);
    let report = r
        .world
        .auto_set_points(OWNER, sf_game::autoset::CAMPAIGN_BUILD);
    assert_eq!(
        report,
        sf_game::autoset::AutoSetReport {
            stat_points: before.stat_points,
            ability_points: before.ability_points
        },
        "every point is spent"
    );
    let after = r.world.hero_progress_of(OWNER).unwrap();
    assert_eq!(
        (after.stat_points, after.ability_points),
        (0, 0),
        "nothing is left to spend"
    );
    // Build 0's level-2 sheet is 25, 30, 30, 25, 40, 35, 25 in the table's order
    // (Strength, Stamina, Dexterity, Agility, Intelligence, Wisdom, Charisma): the creation
    // sheet's 25s leave only Stamina short, so every attribute point goes there.
    assert_eq!(
        base(&r.world, AttributeId::Stamina),
        sta_before + before.stat_points,
        "the pool empties along the table's order"
    );
    // The level-2 plan is [7,0,1] [7,1,1] [1,0,1] [1,2,1]: the two black-magic lines are
    // already at their target, so the point learns light combat's school line.
    let slots = r.world.xp.abilities(OWNER).unwrap();
    assert!(
        slots.contains(&[1, 0, 1]),
        "a line of the plan the hero had not begun is learned: {slots:?}"
    );
}

#[test]
fn the_engine_table_grants_every_combat_art_at_its_level() {
    let Some(mut r) = rig(Archetype::LightFighter) else {
        println!("skip: install absent");
        return;
    };
    // Train the three trees level by level over the whole 1..=17 range. Each pass installs only
    // the arts whose threshold it reaches, in the engine's slot/level order.
    let mut slots = vec![[0xFFu8; 3]; 10];
    for level in 1..=17u8 {
        slots[0] = [1, 0, level];
        slots[1] = [2, 0, level];
        slots[2] = [3, 0, level];
        r.world.xp.set_abilities(OWNER, slots.clone());
        let want: &[u16] = match level {
            1 => &[3211, 3207, 3215],
            2 => &[3212, 3208],
            4 => &[3213, 3209, 3216],
            6 => &[3214, 3210, 3217],
            14 => &[7315],
            17 => &[7316, 7314],
            _ => &[],
        };
        assert_eq!(
            r.world.learn_ability_spells(OWNER),
            want,
            "ability level {level}"
        );
    }
    // A second pass adds nothing.
    assert!(r.world.learn_ability_spells(OWNER).is_empty());
    let book = r.world.known_spell_items(OWNER);
    assert_eq!(book.len(), 14);
    for item in [
        3207, 3208, 3209, 3210, 3211, 3212, 3213, 3214, 3215, 3216, 3217, 7314, 7315, 7316,
    ] {
        assert!(book.contains(&item), "item {item} in the book");
        assert!(r.world.handlers.spells.spell_of_item(item).is_some());
    }
    // Every one of them has a spell row the engine maps to a known handler.
    for item in &book {
        let spell = r.world.handlers.spells.spell_of_item(*item).unwrap();
        let row = r.world.handlers.spells.row(spell).unwrap();
        assert!(
            spells::IMPLEMENTED_JOBS.contains(&spells::spell_job(row.line)),
            "item {item} spell {spell} line {} job {}",
            row.line,
            spells::spell_job(row.line)
        );
    }
}

#[test]
fn every_level_granted_spell_casts_with_its_mana_and_recast() {
    let Some(mut r) = rig(Archetype::LightFighter) else {
        println!("skip: install absent");
        return;
    };
    let mut slots = vec![[0xFFu8; 3]; 10];
    slots[0] = [1, 0, 17];
    slots[1] = [2, 0, 17];
    slots[2] = [3, 0, 17];
    r.world.xp.set_abilities(OWNER, slots);
    r.world.learn_ability_spells(OWNER);
    let book = r.world.known_spell_items(OWNER);
    assert_eq!(book.len(), 14);
    let mut planner = GridPlanner;
    for item in book {
        let spell = r.world.handlers.spells.spell_of_item(item).unwrap();
        let row = r.world.handlers.spells.row(spell).unwrap().clone();
        // The cast test (SPELL-01-04): a friend target (the caster itself), enough mana, no
        // recharge left from the previous art.
        r.world.figure_mut(r.hero).unwrap().stats.mana.set_used(0);
        // Wait out the previous art's 2 s global cooldown (SPELL-01-07).
        for _ in 0..30 {
            if r.world.can_cast(r.hero, spell, r.hero).is_ok() {
                break;
            }
            r.world.step(&mut planner);
            let _ = r.world.take_events();
        }
        assert_eq!(
            r.world.can_cast(r.hero, spell, r.hero),
            Ok(()),
            "item {item} spell {spell} (line {}) can cast",
            row.line
        );
        r.world
            .try_order_cast(r.hero, spell, r.hero)
            .unwrap_or_else(|e| panic!("item {item} spell {spell} order: {e:?}"));
        let mut added = false;
        let mut paid = 0u16;
        let mut unsupported = false;
        for _ in 0..40 {
            r.world.step(&mut planner);
            for event in r.world.take_events() {
                match event {
                    GameEvent::SpellAdded { spell: s, .. } if s == spell => added = true,
                    GameEvent::ManaPaid { amount, .. } => paid = paid.saturating_add(amount),
                    GameEvent::SpellUnsupported { spell: s } if s == spell => unsupported = true,
                    _ => {}
                }
            }
            if added {
                break;
            }
        }
        assert!(added, "item {item} spell {spell} reached the spell table");
        assert_eq!(paid, 25, "item {item} spell {spell} paid its mana");
        assert!(!unsupported, "item {item} spell {spell} has a handler");
        // The cast ends in the resolve and then idle.
        for _ in 0..30 {
            if r.world.figure(r.hero).is_some_and(|f| f.job.id.0 == 42) {
                break;
            }
            r.world.step(&mut planner);
            let _ = r.world.take_events();
        }
        assert_eq!(
            r.world.figure(r.hero).unwrap().job.id.0,
            42,
            "item {item} spell {spell} ends idle"
        );
        // The art is on its 120 s recast now (SPELL-01-07): another order is refused.
        assert_eq!(
            r.world.can_cast(r.hero, spell, r.hero),
            Err(sf_game::spells::CastError::Recharging),
            "item {item} spell {spell} recharges"
        );
    }
}
