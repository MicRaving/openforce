// SPDX-License-Identifier: GPL-3.0-or-later
//! The spell proof of the effects smoke (`--effects`, phase `spells`; SPELL-01-T3): four spells
//! no trace recorded, cast by the hero in Greyfell through the order -> job chain -> spell table
//! path, each from its own GameData row, with frame sequences of their look and a log of every
//! number a handler used and the row column it came from.
//!
//! 1. Rain of Fire (spell 76, line 73, a position spell) at a pack of five wolves;
//! 2. Strength (spell 54, line 52, a blessing) on the hero;
//! 3. Fire Ball (spell 6, line 13, a missile carrying the burn 1572) at a wolf;
//! 4. Summon Skeleton (spell 31, line 29) by the hero;
//! 5. one spell of each family SPELL-01-T2 added (hypnotize, roots, spark, waves, freeze, ...).
//!
//! The shots are `fx_<spell>_<tick>.png`; the log is `spells_log.json` in the run directory.

use super::*;
use sf_game::figure::figure_flags;
use sf_game::Cell;

/// Where a proof spell is aimed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Aim {
    /// At the pack's centre cell.
    Position,
    /// At the first live wolf of the pack.
    Wolf,
    /// At the hero itself.
    Hero,
}

/// The spells of the proof: (name, spell id, ticks to watch, shot every n ticks, aim). The first
/// four are SPELL-01-T3's; the rest are one spell of each family `spells2-l1` added (SPELL-01-T2),
/// by the spell id of its line's first row (`OPENFORCE_SPELL_DUMP`).
const PROOF: [(&str, u16, u32, u32, Aim); 17] = [
    ("rainoffire", 76, 150, 5, Aim::Position),
    ("strength", 54, 60, 6, Aim::Hero),
    ("fireball", 6, 70, 3, Aim::Wolf),
    ("summon", 31, 80, 5, Aim::Hero),
    ("hypnotize", 21, 60, 6, Aim::Wolf),
    ("roots", 2971, 60, 6, Aim::Wolf),
    ("spark", 1615, 50, 5, Aim::Wolf),
    ("waveoffire", 1340, 60, 5, Aim::Hero),
    ("freeze", 7, 50, 5, Aim::Wolf),
    ("petrify", 29, 50, 5, Aim::Wolf),
    ("pestilence", 27, 60, 6, Aim::Wolf),
    ("areafreeze", 3050, 60, 6, Aim::Wolf),
    ("areahypnotize", 3082, 60, 6, Aim::Wolf),
    ("curepoison", 20, 40, 5, Aim::Hero),
    ("thornshield", 49, 50, 5, Aim::Hero),
    ("areahealing", 45, 50, 5, Aim::Hero),
    ("feigndeath", 1669, 50, 5, Aim::Hero),
];

/// The unit of the pack (a Greyfell wolf, unit 750).
const WOLF: u16 = 750;

impl Shell {
    pub(super) fn effects_spells(
        &mut self,
        root: &std::path::Path,
        shoot: bool,
    ) -> R<serde_json::Value> {
        let Some(game) = self.game.as_deref_mut() else {
            return Err(err(ErrorKind::Schema, "no game to cast in"));
        };
        let hero = game.hero();
        let world = game.world_for_script();
        let Some(home) = world.figure(hero).map(|f| f.cell) else {
            return Ok(serde_json::json!({"error": "no hero"}));
        };
        // A pack centre six cells east of the hero on its sector.
        let sector = world.grid.sector(home);
        let centre = (5..=9u16).find_map(|d| {
            let c = Cell::new(home.x + d, home.y);
            (world.grid.passable(c) && world.grid.sector(c) == sector).then_some(c)
        });
        let Some(centre) = centre else {
            return Ok(serde_json::json!({"error": "no open ground by the hero"}));
        };
        let mut pack = Vec::new();
        let mut taken = Vec::new();
        for _ in 0..5 {
            let Some(cell) = world.spawn_cell(centre, &taken) else {
                break;
            };
            taken.push(cell);
            if let Some(slot) = world.spawn_figure(WOLF, cell, 0) {
                if let Some(f) = world.figure_mut(slot) {
                    // Left alone by the fight AI so the shots show the spells, with life enough
                    // for all of them.
                    f.flags |= figure_flags::VIP;
                    f.stats.life.base = f.stats.life.base.max(300);
                }
                pack.push(slot);
            }
        }
        world.set_spellbook(hero, PROOF.iter().map(|p| p.1).collect());
        if let Some(h) = world.figure_mut(hero) {
            // Mana for all four casts; the cost of each is still paid from the row.
            h.stats.mana.base = h.stats.mana.base.max(4000);
            h.stats.mana.used = 0;
            h.flags |= figure_flags::VIP;
        }
        world.handlers.spell_table.notes_on = true;
        world.handlers.spell_table.notes.clear();
        game.set_zoom_step(2);
        // Let the new figures get their models drawn.
        for _ in 0..12 {
            if !self.tick() {
                break;
            }
        }

        let mut casts = serde_json::Map::new();
        // `OPENFORCE_FX_SPELLS=rainoffire,fireball` limits the proof to those spells.
        let only = std::env::var("OPENFORCE_FX_SPELLS").unwrap_or_default();
        for (name, spell, ticks, every, aim) in PROOF {
            if !only.is_empty() && !only.split(',').any(|x| x == name) {
                continue;
            }
            let Some(game) = self.game.as_deref_mut() else {
                break;
            };
            let world = game.world_for_script();
            let row = world.handlers.spells.row(spell).cloned();
            let target = pack.iter().copied().find(|s| {
                world
                    .figure(*s)
                    .is_some_and(|f| !f.has_flag(figure_flags::DEAD))
            });
            let mana_before = world.figure(hero).map_or(0, |f| f.stats.mana.used);
            let strength_before = world.figure(hero).map_or(0, |f| f.stats.strength.max());
            let pack_before: Vec<u16> = pack
                .iter()
                .map(|s| world.figure(*s).map_or(0, |f| f.stats.life.used))
                .collect();
            let ordered = match (aim, target) {
                (Aim::Position, _) => world.try_order_cast_at(hero, spell, centre),
                (Aim::Wolf, Some(t)) => world.try_order_cast(hero, spell, t),
                _ => world.try_order_cast(hero, spell, hero),
            };
            let start = game.tick();
            let mut shots = Vec::new();
            let mut strength_peak = strength_before;
            for k in 0..ticks {
                if !self.tick() {
                    break;
                }
                if let Some(g) = self.game.as_deref() {
                    let s = g
                        .world_ref()
                        .figure(hero)
                        .map_or(0, |f| f.stats.strength.max());
                    strength_peak = strength_peak.max(s);
                }
                if shoot && k % every == 0 {
                    let t = start + u64::from(k) + 1;
                    self.effects_shot(root, &format!("fx_{name}_{t:05}.png"), &mut shots);
                }
            }
            let Some(game) = self.game.as_deref() else {
                break;
            };
            let world = game.world_ref();
            let pack_after: Vec<u16> = pack
                .iter()
                .map(|s| world.figure(*s).map_or(0, |f| f.stats.life.used))
                .collect();
            let summoned: Vec<serde_json::Value> = world
                .figures()
                .filter(|(_, f)| f.master == hero && !f.is_free())
                .map(|(i, f)| serde_json::json!({"slot": i, "unit": f.unit_id, "cell": [f.cell.x, f.cell.y]}))
                .collect();
            casts.insert(
                name.to_string(),
                serde_json::json!({
                    "spell": spell,
                    "row": row.as_ref().map(|r| serde_json::json!({
                        "line": r.line, "mana": r.mana, "cast_ms": r.cast_ms,
                        "recast_ms": r.recast_ms, "range": [r.min_range, r.max_range],
                        "cast_type": [r.relation, r.target_kind], "params": r.params,
                    })),
                    "ordered": format!("{ordered:?}"),
                    "cast_at_tick": start,
                    "mana_paid": world.figure(hero).map_or(0, |f| f.stats.mana.used).saturating_sub(mana_before),
                    "hero_strength": [strength_before, strength_peak],
                    "pack_life_used": [pack_before, pack_after],
                    "summoned": summoned,
                    "shots": shots,
                }),
            );
        }
        // Strength lasts 30000 ms: watch it end.
        let mut strength_end = None;
        for _ in 0..320 {
            if !self.tick() {
                break;
            }
            let Some(g) = self.game.as_deref() else { break };
            let w = g.world_ref();
            let buff = w.figure(hero).map_or(0, |f| f.stats.strength.buff);
            if buff == 0 && strength_end.is_none() {
                strength_end = Some(w.tick);
                break;
            }
        }
        let Some(game) = self.game.as_deref_mut() else {
            return Ok(serde_json::Value::Object(casts));
        };
        let world = game.world_for_script();
        let notes: Vec<serde_json::Value> = world
            .handlers
            .spell_table
            .notes
            .iter()
            .map(|n| {
                serde_json::json!({
                    "tick": n.tick, "spell": n.spell, "line": n.line, "figure": n.figure,
                    "what": n.what, "value": n.value, "source": n.source,
                })
            })
            .collect();
        world.handlers.spell_table.notes_on = false;
        if let Some(h) = world.figure_mut(hero) {
            h.flags &= !figure_flags::VIP;
        }
        let log = serde_json::json!({
            "casts": casts,
            "strength_ended_at": strength_end,
            "pack": pack,
            "notes": notes,
        });
        let path = root.join("spells_log.json");
        if let Ok(text) = serde_json::to_string_pretty(&log) {
            if let Err(e) = std::fs::write(&path, text) {
                eprintln!("spellforce: note: cannot write {}: {e}", path.display());
            }
        }
        Ok(serde_json::json!({
            "log": path.display().to_string(),
            "casts": log.get("casts").cloned(),
            "strength_ended_at": strength_end,
            "notes": log.get("notes").and_then(|n| n.as_array()).map_or(0, Vec::len),
        }))
    }
}
