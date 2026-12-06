// SPDX-License-Identifier: GPL-3.0-or-later
//! The world's side of OpenForce's save format (`SF2-SAVE-WORLD`): which of the world's state is
//! written, and how a world freshly built from the map and the layer stack takes it back
//! (`SF2-SAVE-REBUILD`).

use std::sync::Arc;

use sf2_data::layers::LayerStack;

use super::{Command, Entity, EntityClass, EntityId, UnitRef, World};
use crate::codec::{codec_enum, codec_struct, Codec, CodecError, Reader, Writer};
use crate::goods::RtsTables;

/// A clock above this is no save of a game anyone played (100 ms ticks: 890 million years).
const MAX_TICK: u64 = 1 << 48;

impl Codec for EntityId {
    fn put(&self, w: &mut Writer) {
        w.put(&self.0);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
        Ok(Self(r.get()?))
    }
}

codec_enum!(EntityClass { 0 => Object {}, 1 => Figure {}, 2 => Building {}, 3 => Portal {} });
codec_struct!(UnitRef { id, category });
codec_struct!(Entity {
    id,
    class,
    kind,
    position,
    ground,
    offset,
    rotation,
    tag,
    rts,
    alive,
    owner,
    team,
    unit,
    level,
    stats,
});
codec_enum!(Command {
    0 => Nop {},
    1 => Goto { entity: entity, target: target },
    2 => Attack { entity: entity, target: target },
    3 => Stop { entity: entity },
    4 => Gather { worker: worker, deposit: deposit },
    5 => PlaceBuilding { player: player, building: building, at: at, builder: builder },
    6 => Build { worker: worker, site: site },
    7 => Train { building: building, unit: unit },
    8 => Upgrade { building: building, upgrade: upgrade },
    9 => SetRally { building: building, at: at },
    10 => Cast { caster: caster, spell: spell, target: target },
    11 => RequestPath { start: start, goal: goal, min_state: min_state },
    12 => UsePortal { entity: entity, portal: portal },
    13 => HallRevive { hall: hall, who: who },
});

impl World {
    /// Write everything the world can change after it was loaded (`SF2-SAVE-WORLD`). The map's
    /// own data - terrain, grids, players, teams, kits, resources, the experience table - is not
    /// written: the loader rebuilds it from the same map and layer stack.
    pub fn write_state(&self, w: &mut Writer) {
        // Destructured in full: a field added to the world does not compile until it is placed in
        // one of the two groups.
        let Self {
            // Rebuilt by the load (`SF2-SAVE-REBUILD`).
            obstacles: _,
            building_rows: _,
            product: _,
            layers: _,
            db_records: _,
            width: _,
            height: _,
            levels: _,
            extent: _,
            block: _,
            materials: _,
            flags: _,
            palette_flags: _,
            tags: _,
            players: _,
            clan: _,
            teams: _,
            team_players: _,
            xp_table: _,
            skills: _,
            items: _,
            blocking: _,
            blocking_agreement: _,
            nodes: _,
            kits: _,
            map_resources: _,
            travel_records: _,
            map_figures: _,
            // Saved.
            entities,
            quests,
            inventory,
            dialogs,
            script_flags,
            tech,
            levers,
            abilities,
            cutscenes,
            xp,
            rpg: players_rpg,
            fill_bar_from_book,
            tick,
            rng,
            commands,
            applied_commands,
            scheduler,
            path_results,
            jobs,
            aggro,
            projectiles,
            economy,
            spells,
            travel,
            loot,
            tutorial,
            stored,
            follow,
            sight,
            atmo,
            day,
            money,
            kills,
            weather,
            ai_clans,
            player_teams,
            building_hp,
            endcheck,
        } = self;
        w.put(tick);
        w.put(rng);
        w.put(entities);
        w.put(quests);
        w.put(inventory);
        w.put(dialogs);
        w.put(script_flags);
        w.put(tech);
        w.put(levers);
        w.put(abilities);
        w.put(cutscenes);
        w.put(xp);
        w.put(players_rpg);
        w.put(fill_bar_from_book);
        w.put(commands);
        w.put(applied_commands);
        w.put(scheduler);
        w.put(path_results);
        w.put(jobs);
        w.put(aggro);
        w.put(projectiles);
        w.put(&economy.tables.is_some());
        w.put(economy);
        w.put(spells);
        w.put(loot);
        w.put(tutorial);
        w.put(stored);
        w.put(follow);
        w.put(sight);
        w.put(atmo);
        w.put(day);
        w.put(money);
        w.put(kills);
        w.put(weather);
        crate::clan::write_clans(w, ai_clans);
        w.put(player_teams);
        w.put(building_hp);
        w.put(endcheck);
        travel.write(w);
    }

    /// A copy of this world - built from the same map and layer stack as the saved one - with the
    /// saved state patched in (`SF2-SAVE-REBUILD`). `self` is not changed. `stack` gives back the
    /// economy's tables when the saved world had the economy on.
    ///
    /// # Errors
    ///
    /// [`CodecError`] when the bytes do not hold a world state.
    pub fn read_state(&self, r: &mut Reader<'_>, stack: &LayerStack) -> Result<Self, CodecError> {
        let mut world = self.clone();
        world.tick = r.get()?;
        if world.tick > MAX_TICK {
            return Err(CodecError::Invalid("a clock beyond any game"));
        }
        world.rng = r.get()?;
        world.entities = r.get()?;
        if world
            .entities
            .iter()
            .enumerate()
            .any(|(at, entity)| usize::try_from(entity.id.0).ok() != Some(at))
        {
            return Err(CodecError::Invalid("entity numbers out of order"));
        }
        world.tags.clear();
        let tagged: Vec<(String, EntityId)> = world
            .entities
            .iter()
            .filter_map(|entity| Some((entity.tag.clone()?, entity.id)))
            .collect();
        for (tag, id) in tagged {
            world.index_tag(&tag, id);
        }
        world.quests = r.get()?;
        world.inventory = r.get()?;
        world.dialogs = r.get()?;
        world.script_flags = r.get()?;
        world.tech = r.get()?;
        world.levers = r.get()?;
        world.abilities = r.get()?;
        world.cutscenes = r.get()?;
        world.xp = r.get()?;
        world.rpg = r.get()?;
        world.fill_bar_from_book = r.get()?;
        world.commands = r.get()?;
        world.applied_commands = r.get()?;
        world.scheduler = r.get()?;
        world.path_results = r.get()?;
        world.jobs = r.get()?;
        world.aggro = r.get()?;
        world.projectiles = r.get()?;
        let economy_on: bool = r.get()?;
        world.economy = r.get()?;
        if economy_on {
            world.economy.tables = Some(Arc::new(RtsTables::from_stack(stack)));
        }
        world.spells = r.get()?;
        world.loot = r.get()?;
        world.tutorial = r.get()?;
        world.stored = r.get()?;
        world.follow = r.get()?;
        world.sight = r.get()?;
        let atmo = <crate::atmo::AtmoOverrides as Codec>::get(r)?;
        world.atmo.adopt(atmo);
        world.day = r.get()?;
        world.money = r.get()?;
        world.kills = r.get()?;
        world.weather = r.get()?;
        world.ai_clans = crate::clan::read_clans(r)?;
        world.player_teams = r.get()?;
        world.building_hp = r.get()?;
        world.endcheck = r.get()?;
        world.travel = self.travel.read_for(r)?;
        Ok(world)
    }
}
