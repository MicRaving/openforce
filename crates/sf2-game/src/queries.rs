// SPDX-License-Identifier: GPL-3.0-or-later
//! What the script world asks of the simulation beyond tags and counts
//! (`SF2-SCRIPT-CMD-PLAYERUNITEXISTS`, `-CMD-WORKERJOB`, `-CMD-UNITCHANGERANGE`).
//!
//! The rules here read state the world already keeps — the entities' unit ids and owners, the
//! economy's workers and construction sites — and never start anything: the economy stays off on
//! a campaign map until its own lane turns it on (`SF2-WORLD-ECONOMY`).
//!
//! Sources: `0x0098d870` (`PlayerHasUnitAmount`, the unit-id count), `0x009fed30`
//! (`WorkerHaveJob`, the worker count), `0x0098da30` (`UnitInCircleRange`, the circle query),
//! `0x009ff040` (`BuildingIsAboutToBeBuilt`, the place-building tool; the world answers with its
//! construction site), and `0x00864910` (`FigureChangeUnit`, the figure's unit swap).

use sf2_data::layers::LayerStack;

use crate::gather::Task;
use crate::world::{EntityClass, EntityId, UnitRef, World};

impl World {
    /// How many living entities of `player` carry `unit_id`: the count behind
    /// `PlayerHasUnitAmount{Player, UnitId, Amount}` (`src: 0x0098d870 [decomp]`, which walks the
    /// player's living entities and compares their unit id). Any class counts, as the engine's own
    /// walk only tests the unit id and life.
    #[must_use]
    pub fn unit_amount(&self, player: &str, unit_id: u32) -> usize {
        self.entities
            .iter()
            .filter(|entity| {
                entity.alive
                    && entity.owner.as_deref() == Some(player)
                    && entity.unit.map(|unit| unit.id) == Some(unit_id)
            })
            .count()
    }

    /// `PlayerUnitExists{Player, UnitId, Amount}`: the count is at least `amount`.
    #[must_use]
    pub fn has_unit_amount(&self, player: &str, unit_id: u32, amount: i32) -> bool {
        at_least(self.unit_amount(player, unit_id), amount)
    }

    /// How many living workers gather goods kind `goods`: `WorkerHaveJob{Amount, Job}` with the
    /// gather-silver job (`ktJobGatherSilverConstant`, value 1, `gdsconditionsstate.lua`). The
    /// engine's own counter walks the figures' job (`src: 0x009fed30 [decomp]`); the world's
    /// gathering task is the stand-in for that job and exists only once the economy is on.
    #[must_use]
    pub fn workers_gathering(&self, goods: u8) -> usize {
        let mut count = 0;
        for (id, worker) in &self.economy.workers {
            let alive = self
                .entity(EntityId(*id))
                .is_some_and(|entity| entity.alive && entity.class == EntityClass::Figure);
            if !alive {
                continue;
            }
            if let Task::Gather { deposit, .. } = &worker.task {
                if self
                    .economy
                    .deposits
                    .get(*deposit)
                    .is_some_and(|entry| entry.goods == goods)
                {
                    count += 1;
                }
            }
        }
        count
    }

    /// Is a unit of `unit_type` (`ktUnitTypeNpcConstant` 1, `ktUnitTypeRtsConstant` 2) and
    /// `unit_id` inside the circle (`src: 0x0098da30 [decomp]`: a kind-2 figure query around the
    /// point, filtered by unit id, unit type and — when the form names one — player)? The engine
    /// compares the entity's unit id and unit type words; the world stores both in [`UnitRef`].
    #[must_use]
    pub fn unit_in_circle(
        &self,
        unit_type: i32,
        unit_id: i32,
        at: [f32; 2],
        range: f32,
        player: Option<&str>,
    ) -> bool {
        self.entities.iter().any(|entity| {
            entity.alive
                && entity.class == EntityClass::Figure
                && entity.unit.is_some_and(|unit| {
                    i64::from(unit.category) == i64::from(unit_type)
                        && i64::from(unit.id) == i64::from(unit_id)
                })
                && player.is_none_or(|name| entity.owner.as_deref() == Some(name))
                && (entity.position[0] - at[0]).hypot(entity.position[2] - at[1]) <= range
        })
    }

    /// Is the player placing or building this building id? The engine asks the UI's place-building
    /// tool (`src: 0x009ff040 [decomp]` → `0x00983a50`, the screen's armed build id). The world has
    /// no mouse: its only state for "this building is on its way" is a construction site of the
    /// player with that id. **Stand-in**; the tutorial's OR also reads the unfinished building.
    #[must_use]
    pub fn pending_building(&self, player: &str, building_id: i32) -> bool {
        self.entities.iter().any(|entity| {
            entity.alive
                && entity.class == EntityClass::Building
                && entity.rts
                && entity.owner.as_deref() == Some(player)
                && i64::from(entity.kind) == i64::from(building_id)
                && self.economy.sites.contains_key(&entity.id.0)
        })
    }

    /// Give a building the named team's byte
    /// (`CScriptActionPlayerVanishRTSUnitsAndBuildingChangeTeam`, `src: 0x008657F0 [decomp]`: the
    /// buildings keep their owner and take the team). `false` for anything but a living building.
    pub fn set_building_team(&mut self, building: EntityId, kind: u8) -> bool {
        match self.entity_mut(building) {
            Some(entity) if entity.alive && entity.class == EntityClass::Building => {
                entity.team = Some(kind);
                true
            }
            _ => false,
        }
    }

    /// `FigureUnitChange{Tag, UnitId, Level}` (`CScriptActionFigureChangeUnit`,
    /// `src: 0x00864910 [decomp]`): every living figure carrying the tag becomes a figure of the new
    /// unit id at the given level. The engine reads the old figure's unit type to choose the NPC or
    /// the RTS table and rebuilds the entity in place; the world keeps the entity (same id, tag,
    /// owner, team and position) and replaces its unit, kind, level and stat block. Returns how many
    /// figures changed; a record the stack does not hold changes none.
    pub fn change_unit(
        &mut self,
        stack: &LayerStack,
        tag: &str,
        unit_id: u32,
        level: u16,
    ) -> usize {
        let level = level.max(1);
        let ids: Vec<EntityId> = self
            .living_tagged(tag)
            .filter(|entity| entity.class == EntityClass::Figure)
            .map(|entity| entity.id)
            .collect();
        let mut changed = 0;
        for id in ids {
            let Some(category) = self
                .entity(id)
                .and_then(|entity| entity.unit)
                .map(|u| u.category)
            else {
                continue;
            };
            let unit = UnitRef {
                id: unit_id,
                category,
            };
            let Some(stats) = crate::world::unit_stats(stack, unit, level) else {
                continue;
            };
            if let Some(entity) = self.entity_mut(id) {
                entity.unit = Some(unit);
                entity.kind = unit.id;
                entity.level = level;
                entity.stats = Some(stats);
            }
            self.jobs.register(stack, id, unit);
            changed += 1;
        }
        changed
    }
}

fn at_least(count: usize, amount: i32) -> bool {
    i64::try_from(count).map_or(true, |count| count >= i64::from(amount))
}
