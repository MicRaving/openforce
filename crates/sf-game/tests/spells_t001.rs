// SPDX-License-Identifier: GPL-3.0-or-later
//! The hero's casts of T-001 replayed through the spell table (SPELL-01-T1).
//!
//! For every tick at which the hero's job 7 expires, the hero and its target are put into a world
//! as the trace had them before the tick; the hero's turn runs job 7's code (mana, AddSpell, 138)
//! and the spell pass runs the handler. The resist outcome is the trace's (a spell `deal_damage`
//! from the hero that tick is a hit); everything else is ours: the spell (read from the order),
//! the mana paid, the damage, the target's life and death, and the job the hero ends the tick in
//! (138, or 42 when the spell killed). Needs T-001 (`OPENFORCE_TRACES`) and the install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;

use common::{install_root, job_table, replay_ticks};
use serde_json::Value;
use sf_game::figure::figure_flags;
use sf_game::handlers::{GameEvent, ResistContext, RollSource, SwingContext, SwingRoll};
use sf_game::regen::{apply_regen, regen_due};
use sf_game::spells::{resist_chance, SpellCatalog};
use sf_game::{GameRng, GridPlanner, JobId, MapGrid, World};

const HERO: u16 = 167;

struct TraceResist(bool);

impl RollSource for TraceResist {
    fn swing(&mut self, _: &mut GameRng, _: &SwingContext) -> SwingRoll {
        SwingRoll { raw: 0, hit: false }
    }
    fn resisted(&mut self, _: &mut GameRng, _: &ResistContext) -> bool {
        self.0
    }
}

fn load_events() -> BTreeMap<u64, Vec<Value>> {
    use std::io::BufRead;
    let path = common::traces_dir().join("T-001.jsonl");
    let mut map = BTreeMap::new();
    let Ok(file) = std::fs::File::open(path) else {
        return map;
    };
    for line in std::io::BufReader::new(file).lines() {
        let v: Value = serde_json::from_str(&line.unwrap()).unwrap();
        if v["kind"] == "tick" {
            if let Some(events) = v["events"].as_array() {
                if !events.is_empty() {
                    map.insert(v["tick"].as_u64().unwrap(), events.clone());
                }
            }
        }
    }
    map
}

fn at(e: &Value, i: usize) -> u64 {
    e[i].as_u64().unwrap_or(0)
}

#[test]
fn the_starter_kits_memorise_spells_with_handlers() {
    let Some(install) = install_root() else {
        println!("skip: install absent");
        return;
    };
    let Some(any) = common::corpus_map("figure_templates/starterkit/sk_0701.des") else {
        println!("skip: corpus absent");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = SpellCatalog::from_database(&db);
    let dir = any.parent().unwrap();
    let mut handled = 0;
    let mut kits = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if !name.starts_with("sk_0") {
            continue;
        }
        let doc = sf_assets::DesDocument::parse(&std::fs::read(&path).unwrap()).unwrap();
        let kit = sf_game::StarterKit::from_des(&doc);
        let bar = kit.bar_spells(&catalog);
        if bar.is_empty() {
            continue;
        }
        kits += 1;
        let jobs: Vec<u16> = bar
            .iter()
            .map(|s| sf_game::spells::spell_job(catalog.row(*s).unwrap().line))
            .collect();
        let ok = jobs
            .iter()
            .all(|j| sf_game::spells::IMPLEMENTED_JOBS.contains(j));
        if ok {
            handled += 1;
        }
        println!("{name}: spells {bar:?} jobs {jobs:?} handled {ok}");
        if name == "sk_0701.des" {
            assert_eq!(bar, vec![14], "the black mage memorises Pain");
        }
    }
    println!("{handled} of {kits} kits' spells have handlers");
    assert_eq!(kits, 12);
    // Every kit's spells run, Self Illusion (job 104) included (spells2-l1).
    assert_eq!(handled, 12);
}

#[test]
fn the_heros_casts_resolve_as_in_the_engine() {
    let Some(install) = install_root() else {
        println!("skip: install absent");
        return;
    };
    let events = load_events();
    if events.is_empty() {
        println!("skip: trace T-001 absent");
        return;
    }
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = SpellCatalog::from_database(&db);
    let jobs = job_table(&install);

    let mut casts = 0u32;
    let mut spell_known = 0u32;
    let mut mana_equal = 0u32;
    let mut life_equal = 0u32;
    let mut damage_equal = 0u32;
    let mut job_equal = 0u32;
    let mut chances = Vec::new();
    let mut lines = Vec::new();
    replay_ticks("T-001", |view| {
        let (Some(before), Some(after)) = (
            view.before.get(&HERO),
            view.changed
                .iter()
                .find(|(i, _)| *i == HERO)
                .map(|(_, f)| f),
        ) else {
            return;
        };
        if before.job.id != JobId::CAST_RESOLVE || after.job.id == JobId::CAST_RESOLVE {
            return;
        }
        casts += 1;
        let target = before.job.target.index;
        let tick_events = events.get(&view.tick).cloned().unwrap_or_default();
        let hit_event = tick_events
            .iter()
            .find(|e| e[0] == "deal_damage" && at(e, 2) == u64::from(HERO) && at(e, 5) == 1);
        let engine_damage = hit_event.map_or(0, |e| at(e, 4) as u16);
        let mut world = World::new(MapGrid::flat(512), jobs.clone());
        world.tick = view.tick - 1;
        world.handlers.spells = catalog.clone();
        world.handlers.rolls = Box::new(TraceResist(hit_event.is_none()));
        world.insert(HERO, before.clone());
        let target_before = view.before.get(&target).cloned();
        if let Some(t) = &target_before {
            world.insert(target, t.clone());
        }
        world.tick = view.tick;
        world.step_figure(HERO, &mut GridPlanner);
        world.step_spells();
        let ours = world.figure(HERO).unwrap().clone();
        let spell = before.job.action_sub;
        if catalog.row(spell).is_some() {
            spell_known += 1;
        }
        // The hero's regeneration pulse can fall on the same tick (FIG-STAT-09).
        let mut ours_hero = ours.clone();
        if regen_due(HERO, view.tick) {
            apply_regen(&mut ours_hero);
        }
        if ours_hero.stats.mana.used == after.stats.mana.used {
            mana_equal += 1;
        }
        let jobs_match = ours.job.id == after.job.id;
        if jobs_match {
            job_equal += 1;
        }
        let ours_damage = world
            .take_events()
            .iter()
            .find_map(|e| match e {
                GameEvent::SpellResolved { damage, .. } => Some(*damage),
                _ => None,
            })
            .unwrap_or(0);
        if ours_damage == engine_damage {
            damage_equal += 1;
        }
        let engine_target = view
            .changed
            .iter()
            .find(|(i, _)| *i == target)
            .map(|(_, f)| f.clone())
            .or_else(|| target_before.clone());
        let ours_target = world.figure(target).cloned();
        let (mut life_ok, mut life_text) = (false, String::new());
        if let (Some(mut o), Some(e)) = (ours_target, engine_target) {
            if regen_due(target, view.tick) && !o.has_flag(figure_flags::DEAD) {
                apply_regen(&mut o);
            }
            life_ok = o.stats.life.used == e.stats.life.used
                && o.has_flag(figure_flags::DEAD) == e.has_flag(figure_flags::DEAD);
            life_text = format!(
                "target {target} life used {} -> ours {} engine {}{}",
                target_before.as_ref().map_or(0, |t| t.stats.life.used),
                o.stats.life.used,
                e.stats.life.used,
                if e.has_flag(figure_flags::DEAD) {
                    " (dies)"
                } else {
                    ""
                }
            );
            if let Some(t) = &target_before {
                chances.push(resist_chance(before, t, catalog.school_of(spell), 0, None));
            }
        }
        if life_ok {
            life_equal += 1;
        }
        lines.push(format!(
            "tick {}: spell {spell} mana used {} -> ours {} engine {}; damage ours {ours_damage} engine {engine_damage}; {life_text}; job ours {} engine {}",
            view.tick,
            before.stats.mana.used,
            ours_hero.stats.mana.used,
            after.stats.mana.used,
            ours.job.id.0,
            after.job.id.0
        ));
    });
    if casts == 0 {
        println!("skip: no casts replayed");
        return;
    }
    for l in &lines {
        println!("{l}");
    }
    println!(
        "casts {casts}: spell known {spell_known}, mana {mana_equal}, damage {damage_equal}, target life {life_equal}, end job {job_equal}; resist chances {chances:?}"
    );
    assert_eq!(casts, 15, "T-001 has 15 hero casts");
    assert_eq!(spell_known, casts);
    assert_eq!(mana_equal, casts);
    assert_eq!(damage_equal, casts);
    assert_eq!(life_equal, casts);
    assert_eq!(job_equal, casts);
}

#[test]
fn the_item_effect_table_feeds_the_weapon_enchants() {
    let Some(install) = install_root() else {
        println!("skip: install absent");
        return;
    };
    let cff = install.join("data").join("GameData.cff");
    let db = sf_data::Database::load(&cff).unwrap();
    let mut w = World::new(MapGrid::flat(4), job_table(&install));
    w.handlers.spells = SpellCatalog::from_database(&db);
    // Chunk 2014 slots 1..3 of item 29 (a one-handed weapon): three effect spells.
    assert_eq!(w.item_effects(29), Some(&[210, 701, 712]));
    // A weapon with no effect row.
    assert_eq!(w.item_effects(684), None);
}
