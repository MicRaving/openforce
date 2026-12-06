// SPDX-License-Identifier: GPL-3.0-or-later
//! The unit queues of the buildings (`SF2-RTS-PRODUCE`, `SF2-RTS-CANPRODUCE`, `SF2-RTS-POP`).
//!
//! A building keeps a queue of at most ten units; the head counts its record's production time
//! down and, at zero, becomes a figure at the building. The order is gated exactly as the
//! engine's gate runs (`src: 0x00838F70 [decomp]`): queue length, then the worker cap or the
//! population (`limit < used + queued + cost` refuses), then the Titan rule, then the cost list,
//! then the unit's building and upgrade requirements (`src: 0x007E1EA0 [decomp]`).
//!
//! Stand-ins, each stated where used: the cost leaves the stock at queueing (the writer of the
//! goods map was not found), the spawn point beside the building and the rally point
//! (`SF2-RTS-RALLY`: the engine's spawn path does not read the aspect).
//!
//! The trainer is the building row's own list (`SF2-RTS-PRODUCE`, `src: 0x00A52300 [decomp]`); the
//! unit row's `building_ids` are requirements (`src: 0x007E1EA0 [decomp]`), which retires the
//! earlier stand-in that trained a worker at any building of unit limit 10 or more.

use sf2_data::UnitBase;

use crate::economy::{ticks_of, EconomyEvent, Refusal};
use crate::goods;
use crate::jobs::BUILDING_RADIUS;
use crate::stats::FigureStats;
use crate::world::{Entity, EntityClass, EntityId, UnitRef, World};

/// The most units one building's queue holds (`src: 0x00838F70 [decomp]`: the gate refuses an
/// order when the aspect's queue is full; `SF2-RTS-PRODUCE` "capped at 10").
pub const QUEUE_CAP: usize = 10;

/// The most workers a player fields, queued ones included: the word at the player object's
/// `+0x10A`, set to 60 when the player is built (`src: 0x007E5BA0 [decomp]`) and read by the
/// gate (`src: 0x00838F70`) and the queue step (`src: 0x00838200`). No other writer of it was
/// found beside the save/load.
pub const WORKER_CAP: u32 = 60;

/// The ring a trained unit appears on: the building's cylinder plus this much (**stand-in**; the
/// spawn path's placement was not read).
const SPAWN_MARGIN: f32 = 1.5;

/// One queued unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) unit: u32,
    /// Ticks left; counted for the head only.
    pub(crate) remaining: u64,
}

/// A building's queue.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Queue {
    pub(crate) entries: Vec<Entry>,
}

impl Queue {
    pub(crate) fn words(&self) -> Vec<u64> {
        self.entries
            .iter()
            .flat_map(|entry| [u64::from(entry.unit), entry.remaining])
            .collect()
    }
}

impl World {
    /// The `Train` order.
    pub(crate) fn train(&mut self, building: EntityId, unit: u32) {
        let Some(tables) = self.economy.tables.clone() else {
            return;
        };
        let Some(owner) = self.owner_of(building) else {
            self.refuse(Refusal::BadEntity);
            return;
        };
        let Some(kind) = self
            .entity(building)
            .filter(|e| e.class == EntityClass::Building && e.rts)
            .map(|e| e.kind)
        else {
            self.refuse(Refusal::BadEntity);
            return;
        };
        if !self.building_complete(building) {
            self.refuse(Refusal::NotComplete);
            return;
        }
        let building_id = u16::try_from(kind).unwrap_or(0);
        let (Some(info), Some(place)) = (tables.unit(unit), tables.building(building_id)) else {
            self.refuse(if tables.unit(unit).is_none() {
                Refusal::NoSuchUnit
            } else {
                Refusal::NoSuchBuilding
            });
            return;
        };
        let queued_here = self
            .economy
            .queues
            .get(&building.0)
            .map_or(0, |queue| queue.entries.len());
        if queued_here >= QUEUE_CAP {
            self.refuse(Refusal::QueueFull);
            return;
        }
        let pop = self.population(&owner);
        // The trainer is the producing building's own list (`src: 0x00A52300 [decomp]`: the
        // engine builds its trainable map from the building rows). The engine's order gate
        // (`0x00838F70`) does not repeat the test; no order reaches it otherwise - the menu and
        // the computer player both read this list - so the world's command applies it.
        if !place.trained_units.contains(&unit) {
            self.refuse(Refusal::NotTrainedHere);
            return;
        }
        if goods::is_worker(unit) {
            // `src: 0x00838F70`: `cap < workers + 1 + queued` refuses, on the player's cap.
            if pop.workers + pop.queued_workers + 1 > WORKER_CAP {
                self.refuse(Refusal::WorkerCap);
                return;
            }
        } else if pop.limit < pop.used + pop.queued + u32::from(info.pop_cost) {
            self.refuse(Refusal::PopulationCap);
            return;
        }
        if goods::is_titan(unit) && self.titan_exists(&owner, unit) {
            self.refuse(Refusal::TitanExists);
            return;
        }
        if !self.can_afford(&owner, &info.costs) {
            self.refuse(Refusal::CannotAfford);
            return;
        }
        if !self.requirements_met(&owner, &info.building_ids, &info.upgrade_ids) {
            self.refuse(Refusal::MissingRequirement);
            return;
        }
        self.pay(&owner, &info.costs);
        self.economy
            .queues
            .entry(building.0)
            .or_default()
            .entries
            .push(Entry {
                unit,
                remaining: ticks_of(info.time_ms).max(1),
            });
    }

    /// The gate's last step (`src: 0x007E1EA0 [decomp]`): when the unit's row lists buildings, the
    /// player must own a finished, living building of **one** of the ids (the scan keeps looking
    /// after a hit and the result is only tested once, after the whole list); every upgrade id the
    /// row lists must be in the player's upgrade set (each id is looked up in the player's set and
    /// a missing one refuses). **Stand-in:** the writer of that set (player `+0x138`) was not read;
    /// the world holds it as the upgrades finished on the player's living buildings.
    fn requirements_met(&self, owner: &str, buildings: &[u16], upgrades: &[u16]) -> bool {
        if !buildings.is_empty()
            && !buildings
                .iter()
                .any(|id| self.buildings_matching(owner, i64::from(*id), 0, true) > 0)
        {
            return false;
        }
        upgrades.iter().all(|upgrade| {
            self.economy.upgrades.iter().any(|(building, state)| {
                state.done.contains(upgrade)
                    && self
                        .entity(EntityId(*building))
                        .is_some_and(|e| e.alive && e.owner.as_deref() == Some(owner))
            })
        })
    }

    /// "Looks for an existing entity of the same kind before allowing another one"
    /// (`SF2-RTS-CANPRODUCE` step 3): a living figure of the unit, or one waiting in a queue.
    fn titan_exists(&self, owner: &str, unit: u32) -> bool {
        let figure = self.entities.iter().any(|e| {
            e.alive
                && e.owner.as_deref() == Some(owner)
                && e.unit
                    == Some(UnitRef {
                        id: unit,
                        category: 2,
                    })
        });
        figure
            || self.economy.queues.iter().any(|(building, queue)| {
                self.entity(EntityId(*building))
                    .is_some_and(|e| e.owner.as_deref() == Some(owner))
                    && queue.entries.iter().any(|entry| entry.unit == unit)
            })
    }

    pub(crate) fn step_production(&mut self) {
        let ids: Vec<u32> = self.economy.queues.keys().copied().collect();
        for raw in ids {
            let building = EntityId(raw);
            if !self.entity(building).is_some_and(|e| e.alive) {
                self.economy.queues.remove(&raw);
                continue;
            }
            let Some(queue) = self.economy.queues.get_mut(&raw) else {
                continue;
            };
            let Some(head) = queue.entries.first_mut() else {
                continue;
            };
            head.remaining = head.remaining.saturating_sub(1);
            if head.remaining > 0 {
                continue;
            }
            let unit = head.unit;
            // A figure that finds no room waits at zero and tries again next tick.
            let Some(figure) = self.spawn_trained(building, unit) else {
                continue;
            };
            if let Some(queue) = self.economy.queues.get_mut(&raw) {
                if !queue.entries.is_empty() {
                    queue.entries.remove(0);
                }
            }
            let tick = self.tick;
            self.economy.events.push(EconomyEvent::UnitTrained {
                tick,
                building,
                figure,
                unit,
            });
            if let Some(at) = self.economy.rally.get(&raw).copied() {
                self.order_goto(figure, at);
            }
        }
    }

    /// The first standable point on a ring around the building, east first and clockwise.
    fn spawn_point(&self, building: EntityId) -> Option<[f32; 2]> {
        let centre = self.xz(building)?;
        let radius = BUILDING_RADIUS + SPAWN_MARGIN;
        let diagonal = radius * std::f32::consts::FRAC_1_SQRT_2;
        let offsets = [
            [radius, 0.0],
            [diagonal, diagonal],
            [0.0, radius],
            [-diagonal, diagonal],
            [-radius, 0.0],
            [-diagonal, -diagonal],
            [0.0, -radius],
            [diagonal, -diagonal],
        ];
        offsets
            .iter()
            .map(|o| [centre[0] + o[0], centre[1] + o[1]])
            .find(|at| self.standable(*at))
    }

    /// Make the figure of a trained unit from the record the economy holds: level 1 (**stand-in**:
    /// an RTS unit's level is not stored in its row), owned by the building's owner and in its
    /// team.
    fn spawn_trained(&mut self, building: EntityId, unit: u32) -> Option<EntityId> {
        let tables = self.economy.tables.clone()?;
        let info = tables.unit(unit)?;
        let mut stats = FigureStats::from_unit(&UnitBase::of(&info.record)?, 1)?;
        stats.seed_spells(&info.record);
        let at = self.spawn_point(building)?;
        let (owner, team) = {
            let e = self.entity(building)?;
            (e.owner.clone(), e.team)
        };
        let ground = self.height_at(at[0], at[1]);
        let id = EntityId(u32::try_from(self.entities.len()).ok()?);
        self.entities.push(Entity {
            id,
            class: EntityClass::Figure,
            kind: unit,
            position: [at[0], ground.unwrap_or(0.0), at[1]],
            ground,
            offset: 0.0,
            rotation: [0.0; 3],
            tag: None,
            rts: false,
            alive: true,
            owner,
            team,
            unit: Some(UnitRef {
                id: unit,
                category: 2,
            }),
            level: 1,
            stats: Some(stats),
        });
        self.jobs.register_record(id, &info.record);
        Some(id)
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(Entry { unit, remaining });
crate::codec::codec_struct!(Queue { entries });

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_queue_hashes_its_entries() {
        let a = Queue::default();
        let b = Queue {
            entries: vec![Entry {
                unit: 69,
                remaining: 40,
            }],
        };
        assert_ne!(a.words(), b.words());
        assert_eq!(QUEUE_CAP, 10);
    }
}
