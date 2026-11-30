// SPDX-License-Identifier: GPL-3.0-or-later
//! The player's orders for a goal: the same `World::order_*` commands a human's clicks send, so
//! the headless walker and the game app drive the avatar alike (CAMPAIGN-WALK-01). Nothing here
//! writes the world: each arm issues one player command.

use std::collections::BTreeSet;

use sf_game::{Cell, World};
use sf_scriptapi::model::Model;

use crate::plan::Goal;

/// The cell of the scripted map object whose script id is `npc` (SCRIPT-01-04), when no figure
/// carries it.
pub fn object_cell(world: &World, npc: u32) -> Option<Cell> {
    if world.find_npc(npc).is_some() {
        return None;
    }
    world
        .map_objects
        .iter()
        .find(|o| o.script_id == npc)
        .map(|o| o.cell)
}

/// The cell a goal aims at (the NPC's or object's, a figure's, or the map cell), for the goal's
/// distance and reachability. `None` when the goal's subject is gone.
pub fn goal_cell(world: &World, goal: &Goal) -> Option<Cell> {
    match goal {
        Goal::Talk(npc) => world
            .find_npc(*npc)
            .and_then(|s| world.figure(s))
            .map(|f| f.cell)
            .or_else(|| object_cell(world, *npc)),
        Goal::Reach { x, y, .. } => Some(Cell::new(*x, *y)),
        Goal::Kill(slot) | Goal::Loot(slot) => world.figure(*slot).map(|f| f.cell),
        Goal::Chest { x, y, .. } | Goal::Claim { x, y, .. } => Some(Cell::new(*x, *y)),
        Goal::Demolish { building, .. } => world
            .buildings
            .iter()
            .find(|(i, _)| i == building)
            .map(|(_, b)| b.cell),
        Goal::Portal { index, .. } => world.portals.get(usize::from(*index)).map(|p| p.cell),
    }
}

/// The id of the scripted map object whose script id is `npc`, when it is a talk object.
pub fn talk_object_of(world: &World, npc: u32) -> Option<u16> {
    world
        .map_objects
        .iter()
        .find(|o| o.script_id == npc)
        .map(|o| o.id)
        .filter(|id| world.talk_object(*id).is_some())
}

/// Give the order `goal` needs, as the player's click would.
pub fn order_goal(world: &mut World, avatar: u16, goal: &Goal) {
    match goal {
        Goal::Talk(npc) => {
            if let Some(slot) = world.find_npc(*npc) {
                world.order_talk(avatar, slot);
            } else if let Some(object) = talk_object_of(world, *npc) {
                world.order_talk_object(avatar, object);
            } else if let Some(cell) = object_cell(world, *npc) {
                let to = world.standing_place_near(avatar, cell, 3).unwrap_or(cell);
                world.order_walk(avatar, to, true);
            }
        }
        Goal::Reach { x, y, .. } => {
            let cell = Cell::new(*x, *y);
            let to = world.standing_place_near(avatar, cell, 4).unwrap_or(cell);
            world.order_walk(avatar, to, true);
        }
        Goal::Kill(slot) => world.order_attack(avatar, *slot),
        Goal::Loot(corpse) => world.order_loot(avatar, *corpse),
        Goal::Claim { object, x, y } => {
            let to = world
                .claim_spot(avatar, *object)
                .unwrap_or(Cell::new(*x, *y));
            world.order_walk(avatar, to, true);
        }
        Goal::Chest { x, y, .. } => {
            let cell = Cell::new(*x, *y);
            let to = world.standing_place_near(avatar, cell, 3).unwrap_or(cell);
            world.order_walk(avatar, to, true);
        }
        Goal::Demolish { building, .. } => {
            world.order_attack_building(avatar, *building);
        }
        Goal::Portal { index, .. } => {
            world.order_use_portal(avatar, usize::from(*index));
        }
    }
}

/// The scripted objects whose machines wait on a `DialogBegin` (INPUT-01-07): the objects the
/// player can talk to. The world marks them (`MapObjectTable::mark_dialogs`) so a `Talk` goal
/// reaches an object, not only a figure.
pub fn dialog_objects(model: &Model) -> BTreeSet<u32> {
    model
        .machines
        .iter()
        .filter(|m| {
            m.states.iter().any(|s| {
                model.states.get(*s).is_some_and(|s| {
                    s.transitions.iter().any(|t| {
                        model.transitions.get(*t).is_some_and(|t| {
                            let mut conds = Vec::new();
                            crate::plan::leaves(model, &t.conditions, &mut conds, 0);
                            conds.iter().any(|c| {
                                model.node(*c).is_some_and(|n| n.class == "CGdsDialogBegin")
                            })
                        })
                    })
                })
            })
        })
        .map(|m| m.npc_id)
        .collect()
}
