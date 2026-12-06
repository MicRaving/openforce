// SPDX-License-Identifier: GPL-3.0-or-later
//! Objects a script places or changes while the world runs (`SF2-SCRIPT-CMD-OBJECTVANISH`).
//!
//! `ObjectSpawn{ObjectId, X, Y, Direction, Tag}` builds `CScriptActionPlaceObject(objectId, x, y,
//! direction, tag)`; `ObjectChange{Tag, ObjectId, X, Y, Direction}` and `ObjectVanish{Tag}` build
//! `CScriptActionChangeObject(tag, objectId, x, y, direction)` (`GdsActionsSpawn.lua`). The
//! engine's place call creates an object of the type the id names (an id of 0 creates nothing) at
//! the position with the direction, and gives it a script tag only when the string is not empty
//! (`src: 0x008637F0 [decomp]`); the change call resolves the tag to **one** entity, which must
//! be an object (`+0x8 == 3`): with object id 0 it removes it, with its own id it only sets the
//! direction, and with another id it replaces it at the new position (`src: 0x008627E0
//! [decomp]`, the delete variant is `ObjectVanish`, `SF2-SCRIPT-CMD-OBJECTVANISH`).
//!
//! The object's type is an id of the map's object table (chunk `1001` records name it,
//! `SF2-MAP-OBJECTS`); the world keeps it as [`Entity::kind`] on an [`EntityClass::Object`],
//! exactly as a placed object carries it, so a script and a later renderer read one field.

use crate::world::{EntityClass, EntityId, Spawn, UnitRef, World};

/// What a script asks the world to place (`ObjectSpawn`).
#[derive(Debug, Clone, Copy)]
pub struct ObjectSpawn<'a> {
    /// The object type (`ktObjectIdParam`: an id of the map's object records, `SF2-MAP-OBJECTS`).
    pub kind: u32,
    /// The script tag; an empty one places an untagged object (`src: 0x008637F0 [decomp]`).
    pub tag: Option<&'a str>,
    /// Where it stands, `[x, z]` in world units (the script's `X` and `Y`).
    pub at: [f32; 2],
    /// The direction the script gives, in radians (`ktDirectionAngleParam`, the parameter layer
    /// converts the script's degrees).
    pub direction: f32,
}

impl World {
    /// `ObjectSpawn{ObjectId, X, Y, Direction, Tag}`: place an object, `None` for object id 0 or
    /// a position or direction that is not finite.
    pub fn spawn_object(&mut self, spawn: ObjectSpawn<'_>) -> Option<EntityId> {
        if spawn.kind == 0 || !finite(spawn.at, spawn.direction) {
            return None;
        }
        let tag = spawn.tag.filter(|tag| !tag.is_empty());
        let ground = self
            .terrain()
            .and_then(|terrain| terrain.height_at(spawn.at[0], spawn.at[1]));
        let id = EntityId(u32::try_from(self.entities.len()).ok()?);
        let y = ground.unwrap_or(0.0);
        self.entities.push(crate::world::Entity {
            id,
            class: EntityClass::Object,
            kind: spawn.kind,
            position: [spawn.at[0], y, spawn.at[1]],
            ground,
            offset: 0.0,
            rotation: [0.0, spawn.direction, 0.0],
            tag: tag.map(str::to_owned),
            rts: false,
            alive: true,
            owner: None,
            team: None,
            unit: None,
            level: 0,
            stats: None,
        });
        if let Some(tag) = tag {
            self.index_tag(tag, id);
        }
        Some(id)
    }

    /// `ObjectChange{Tag, ObjectId, X, Y, Direction}` on the one entity the tag means, which must
    /// be an object: object id 0 removes it (`ObjectVanish`), its own id only turns it, another
    /// id replaces it at the new position (`src: 0x008627E0 [decomp]`). `true` when something
    /// changed.
    pub fn change_object(&mut self, tag: &str, kind: u32, at: [f32; 2], direction: f32) -> bool {
        let Some(id) = self.first_tagged(tag) else {
            return false;
        };
        let Some(old) = self
            .entity(id)
            .filter(|e| e.class == EntityClass::Object)
            .map(|e| e.kind)
        else {
            return false;
        };
        if kind == 0 {
            return self.remove_entity(id);
        }
        if !finite(at, direction) {
            return false;
        }
        let ground = self
            .terrain()
            .and_then(|terrain| terrain.height_at(at[0], at[1]));
        let Some(entity) = self.entity_mut(id) else {
            return false;
        };
        entity.rotation = [0.0, direction, 0.0];
        if kind != old {
            entity.kind = kind;
            entity.position = [at[0], ground.unwrap_or(0.0), at[1]];
            entity.ground = ground;
            entity.offset = 0.0;
        }
        true
    }

    /// `FigureRespawn{Tag, X, Y}` / `FigureRespawnToEntity{Tag, TargetTag}`: create the figure the
    /// tag's own map record describes again at `at` (`src: 0x00A345B0 [decomp]`: the respawn forms
    /// take unit, team and level from the script system's record of the tag). `None` when the map
    /// records no figure under the tag.
    pub fn respawn_tagged(
        &mut self,
        stack: &sf2_data::LayerStack,
        tag: &str,
        at: [f32; 2],
    ) -> Option<EntityId> {
        let (unit, level, team): (UnitRef, u16, Option<u8>) = *self.map_figures.get(tag)?;
        let owner = team.and_then(|team| self.team_player(team).map(str::to_owned));
        let spawn = Spawn {
            unit,
            level,
            tag: Some(tag),
            owner: owner.as_deref(),
            at,
        };
        let id = self.spawn_figure(stack, spawn)?;
        // The record's team, also where it links no player.
        if let Some(entity) = self.entity_mut(id) {
            entity.team = team;
        }
        Some(id)
    }
}

fn finite(at: [f32; 2], direction: f32) -> bool {
    at[0].is_finite() && at[1].is_finite() && direction.is_finite()
}
