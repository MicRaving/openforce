// SPDX-License-Identifier: GPL-3.0-or-later
//! Placing, building and upgrading (`SF2-RTS-BUILD-SITE`, `SF2-RTS-BUILD`, `SF2-RTS-BUILDCOST`,
//! `SF2-RTS-UPGRADE`).
//!
//! A building the player places is an entity from the start; it is **under construction** (it
//! counts for nothing: no limit, no queue) until a worker has put its record's construction time
//! into it. The site test is [`crate::placement`]. Stand-ins, each stated where used: the point
//! where the cost leaves the stock (placement; the writer of the goods map was
//! not found, `SF2-RTS` open O3), and that one worker's presence advances construction by one
//! tick of work per tick (the build job is a timer, `src: 0x008C3D50 [decomp]`; how several
//! builders combine is unread).

use crate::economy::{ticks_of, EconomyEvent, Refusal};
use crate::gather::{BuildPhase, Task, Worker};
use crate::goods::{self, BuildingInfo};
use crate::world::{Entity, EntityClass, EntityId, World, TICK_MS};

/// A building under construction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Site {
    pub(crate) building: u16,
    pub(crate) progress_ms: u32,
    pub(crate) total_ms: u32,
}

impl Site {
    pub(crate) fn words(&self) -> [u64; 3] {
        [
            u64::from(self.building),
            u64::from(self.progress_ms),
            u64::from(self.total_ms),
        ]
    }
}

/// The upgrades of one building: the finished ids and the one that runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Upgrades {
    pub(crate) done: Vec<u16>,
    /// `(upgrade id, ticks left)`.
    pub(crate) running: Option<(u16, u64)>,
}

impl Upgrades {
    pub(crate) fn words(&self) -> Vec<u64> {
        let mut out: Vec<u64> = self.done.iter().map(|id| u64::from(*id)).collect();
        if let Some((id, left)) = self.running {
            out.extend([u64::MAX, u64::from(id), left]);
        }
        out
    }
}

impl World {
    /// How many of `player`'s living buildings answer
    /// `PlayerHasBuilding{BuildingId, UpgradeId, OnlyCompleted}` (`src: 0x00A17400 [decomp]`):
    /// the row id matches, the building is finished unless `only_completed` is false, and - when
    /// `upgrade` is not 0 - the building holds that upgrade (`src: 0x00A126B0 [decomp]`; read as
    /// the finished upgrade: the state code the test asks for was not decoded).
    #[must_use]
    pub fn buildings_matching(
        &self,
        player: &str,
        id: i64,
        upgrade: u16,
        only_completed: bool,
    ) -> usize {
        self.entities
            .iter()
            .filter(|e| {
                e.alive
                    && e.class == EntityClass::Building
                    && e.owner.as_deref() == Some(player)
                    && i64::from(e.kind) == id
                    && (!only_completed || !self.economy.sites.contains_key(&e.id.0))
                    && (upgrade == 0
                        || self
                            .economy
                            .upgrades
                            .get(&e.id.0)
                            .is_some_and(|state| state.done.contains(&upgrade)))
            })
            .count()
    }

    /// The `PlaceBuilding` order (`SF2-RTS-BUILD-SITE`).
    pub(crate) fn place_building(
        &mut self,
        player: &str,
        building: u16,
        at: [f32; 2],
        builder: Option<EntityId>,
    ) {
        let Some(tables) = self.economy.tables.clone() else {
            return;
        };
        let Some(info) = tables.building(building).cloned() else {
            self.refuse(Refusal::NoSuchBuilding);
            return;
        };
        if !self.has_player(player) {
            self.refuse(Refusal::NotOwner);
            return;
        }
        if let Some(why) = self.site_refusal(player, at, info.footprint) {
            self.refuse(why);
            return;
        }
        if !self.can_afford(player, &info.costs) {
            self.refuse(Refusal::CannotAfford);
            return;
        }
        self.pay(player, &info.costs);
        let id = self.push_building(player, &info, at);
        self.economy.sites.insert(
            id.0,
            Site {
                building,
                progress_ms: 0,
                total_ms: info.time_ms,
            },
        );
        if let Some(worker) = builder {
            self.order_build(worker, id);
        }
    }

    fn push_building(&mut self, player: &str, info: &BuildingInfo, at: [f32; 2]) -> EntityId {
        let id = EntityId(u32::try_from(self.entities.len()).unwrap_or(u32::MAX));
        let ground = self.height_at(at[0], at[1]);
        let team = self.player_team(player);
        self.entities.push(Entity {
            id,
            class: EntityClass::Building,
            kind: u32::from(info.id),
            position: [at[0], ground.unwrap_or(0.0), at[1]],
            ground,
            offset: 0.0,
            rotation: [0.0; 3],
            tag: None,
            rts: true,
            alive: true,
            owner: Some(player.to_owned()),
            team,
            unit: None,
            level: 0,
            stats: None,
        });
        id
    }

    /// The `Build` order: a worker of the site's owner goes to work on it.
    pub(crate) fn order_build(&mut self, worker: EntityId, site: EntityId) {
        if !self.economy.sites.contains_key(&site.0) {
            self.refuse(Refusal::BadEntity);
            return;
        }
        let worker_owner = self.owner_of(worker);
        if worker_owner.is_none() || worker_owner != self.owner_of(site) {
            self.refuse(Refusal::NotOwner);
            return;
        }
        let is_worker = self.is_live_figure(worker)
            && self
                .entity(worker)
                .and_then(|e| e.unit)
                .is_some_and(|unit| unit.category == 2 && goods::is_worker(unit.id));
        if !is_worker {
            self.refuse(Refusal::NotWorker);
            return;
        }
        self.economy.workers.insert(
            worker.0,
            Worker::new(Task::Build {
                site: site.0,
                phase: BuildPhase::ToSite,
            }),
        );
    }

    /// One tick of work on a site (called per tick for a worker that stands at it).
    pub(crate) fn work_on_site(&mut self, site: u32) {
        if let Some(entry) = self.economy.sites.get_mut(&site) {
            entry.progress_ms = entry.progress_ms.saturating_add(TICK_MS);
        }
    }

    /// Finish every site whose work is done (a site with no construction time is done at once),
    /// and tick the running upgrades.
    pub(crate) fn step_construction(&mut self) {
        let done: Vec<(u32, u16)> = self
            .economy
            .sites
            .iter()
            .filter(|(_, site)| ticks_of(site.progress_ms) >= ticks_of(site.total_ms))
            .map(|(id, site)| (*id, site.building))
            .collect();
        for (id, building) in done {
            self.economy.sites.remove(&id);
            let tick = self.tick;
            self.economy.events.push(EconomyEvent::BuildingFinished {
                tick,
                building: EntityId(id),
                id: building,
            });
        }
        let running: Vec<u32> = self
            .economy
            .upgrades
            .iter()
            .filter(|(_, upgrades)| upgrades.running.is_some())
            .map(|(id, _)| *id)
            .collect();
        for id in running {
            let tick = self.tick;
            let before = self.building_health_max(EntityId(id));
            let Some(upgrades) = self.economy.upgrades.get_mut(&id) else {
                continue;
            };
            let Some((upgrade, left)) = upgrades.running else {
                continue;
            };
            if left > 1 {
                upgrades.running = Some((upgrade, left - 1));
            } else {
                upgrades.running = None;
                upgrades.done.push(upgrade);
                self.economy.events.push(EconomyEvent::UpgradeFinished {
                    tick,
                    building: EntityId(id),
                    upgrade,
                });
                self.rescale_wound(EntityId(id), before);
            }
        }
    }

    /// The `Upgrade` order (`SF2-RTS-UPGRADE`): the building must be finished and own the entry;
    /// the cost leaves the stock at the start (stand-in, as for buildings) and the upgrade runs
    /// for its record's time with no builder. One upgrade runs at a time and they may come in any
    /// order (**stand-ins**: the menu that sequences them is unread, `SF2-RTS` open O2).
    pub(crate) fn start_upgrade(&mut self, building: EntityId, upgrade: u16) {
        let Some(tables) = self.economy.tables.clone() else {
            return;
        };
        let Some(owner) = self.owner_of(building) else {
            self.refuse(Refusal::BadEntity);
            return;
        };
        if !self.building_complete(building) {
            self.refuse(Refusal::NotComplete);
            return;
        }
        let kind = self.entity(building).map_or(0, |e| e.kind);
        let Some(entry) = tables
            .building(u16::try_from(kind).unwrap_or(0))
            .and_then(|info| info.upgrades.iter().find(|entry| entry.id == upgrade))
        else {
            self.refuse(Refusal::NoSuchUpgrade);
            return;
        };
        let busy = self
            .economy
            .upgrades
            .get(&building.0)
            .is_some_and(|state| state.done.contains(&upgrade) || state.running.is_some());
        if busy {
            self.refuse(Refusal::UpgradeBusy);
            return;
        }
        if !self.can_afford(&owner, &entry.costs) {
            self.refuse(Refusal::CannotAfford);
            return;
        }
        self.pay(&owner, &entry.costs);
        let ticks = ticks_of(entry.time_ms).max(1);
        self.economy.upgrades.entry(building.0).or_default().running = Some((upgrade, ticks));
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(Site {
    building,
    progress_ms,
    total_ms
});
crate::codec::codec_struct!(Upgrades { done, running });

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrades_hash_their_state() {
        let a = Upgrades::default();
        let b = Upgrades {
            done: vec![11],
            running: Some((12, 5)),
        };
        assert_ne!(a.words(), b.words());
    }
}
