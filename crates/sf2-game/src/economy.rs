// SPDX-License-Identifier: GPL-3.0-or-later
//! The RTS economy of the world (`SF2-WORLD-ECONOMY`, rules in `SF2-RTS`): the per-player stock,
//! the population counters, the deposits and the command front of the parts that run on it -
//! [`crate::gather`] (workers), [`crate::construction`] (buildings and upgrades),
//! [`crate::placement`] (where a building may stand) and [`crate::production`] (the unit queues). The player kits themselves
//! (chunk 1004's goods records and the type-13 templates of 1006/1007) are [`crate::kits`], and a
//! `PlayerKitTransfer` hands one over here ([`World::transfer_kit`], `SF2-WORLD-KIT`).
//!
//! [`World::load`] turns the economy on for every map: the engine has no "RTS on" state
//! (`SF2-WORLD-ECONOMY-SA`). A world loaded without a layer stack (`World::load_bare`) has no
//! tables and runs no workers.
//!
//! A map load pays nobody: the only goods payer read in the original is a kit transfer
//! (`SF2-WORLD-KIT`).
//!
//! What the original's code was never found to say is a stated **stand-in** at its use (and in
//! `SF2-WORLD-ECONOMY`): the delivery building, where the goods are deducted, the spawn point, the
//! rally consumer, the building that trains workers and the footprint rows.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use sf2_data::layers::LayerStack;

use crate::chain::Phase;
use crate::goods::{self, RtsTables};
use crate::world::{Command, Entity, EntityClass, EntityId, Spawn, World, TICK_MS};

/// The economy's tunable numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EconomyParams {
    /// The goods one collect job takes from its node and one delivery brings home: 10
    /// (`src: 0x00870E1B`, `0x00870AA0 [decomp]`, `SF2-RTS-COLLECT`).
    pub carry: u16,
}

impl Default for EconomyParams {
    fn default() -> Self {
        Self { carry: 10 }
    }
}

/// One deposit a worker can gather from: a map object resource (chunk 1003) whose `kind` is the
/// id of a chunk-9015 row (`SF2-DB-FIELD-9015`). It starts with the row's amount
/// (`src: 0x0081FA60 [decomp]`), each collect takes [`EconomyParams::carry`] off it, clamped at
/// nothing (`src: 0x0081F8B0 [decomp]`), and a node with nothing left is gone
/// (`src: 0x00870E39 [decomp]`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Deposit {
    /// Where it lies, `[x, z]`.
    pub at: [f32; 2],
    /// The goods kind it gives.
    pub goods: u8,
    /// The amount its row states.
    pub amount: u16,
    /// The 9015 row id.
    pub resource: u32,
    /// What is left; 0 means the node is gone.
    pub remaining: u16,
}

/// A player's population counters (`SF2-RTS-POP`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Population {
    /// Population cost of the player's living non-worker RTS units.
    pub used: u32,
    /// Population cost of the non-worker units waiting in the player's queues.
    pub queued: u32,
    /// The sum of the unit limits of the player's completed buildings and upgrades.
    pub limit: u32,
    /// The player's living workers.
    pub workers: u32,
    /// The workers waiting in the player's queues.
    pub queued_workers: u32,
}

/// Why an order was refused; counted in [`World::economy_refusals`], never silently dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Refusal {
    /// The economy was not enabled.
    NotEnabled,
    /// The entity is not a living thing of the right kind.
    BadEntity,
    /// The entity does not belong to the ordering player.
    NotOwner,
    /// The unit is not a worker.
    NotWorker,
    /// The deposit does not exist or gives a goods kind that is not gathered.
    BadDeposit,
    /// The worker has no building of its owner to deliver to.
    NoDeliveryBuilding,
    /// A walk could not be completed.
    Unreachable,
    /// No such building row.
    NoSuchBuilding,
    /// The site covers water or lies off the map.
    BadSite,
    /// The goods are short.
    CannotAfford,
    /// The building is not finished yet.
    NotComplete,
    /// No such unit row.
    NoSuchUnit,
    /// The building does not train that unit.
    NotTrainedHere,
    /// The queue holds ten entries.
    QueueFull,
    /// `limit < used + queued + cost`.
    PopulationCap,
    /// The worker cap of the building is reached.
    WorkerCap,
    /// The player already has (or is training) this Titan.
    TitanExists,
    /// No such upgrade on the building.
    NoSuchUpgrade,
    /// The upgrade is done or another is running.
    UpgradeBusy,
    /// The unit needs a finished building or upgrade the player lacks (`src: 0x007E1EA0
    /// [decomp]`).
    MissingRequirement,
    /// The site reaches into a no-build area (`SF2-RTS-PLACE`).
    NoBuildArea,
    /// Something stands on the site (`SF2-RTS-PLACE`).
    SiteOccupied,
}

/// What happened, for a test or a front end to read.
#[derive(Debug, Clone, PartialEq)]
pub enum EconomyEvent {
    /// A worker delivered goods to its owner's stock.
    Delivered {
        /// The tick.
        tick: u64,
        /// The worker.
        worker: EntityId,
        /// The goods kind.
        goods: u8,
        /// The amount.
        amount: u16,
    },
    /// A building under construction was finished.
    BuildingFinished {
        /// The tick.
        tick: u64,
        /// The building entity.
        building: EntityId,
        /// Its row id.
        id: u16,
    },
    /// A unit left a building's queue.
    UnitTrained {
        /// The tick.
        tick: u64,
        /// The producing building.
        building: EntityId,
        /// The new figure.
        figure: EntityId,
        /// Its unit id.
        unit: u32,
    },
    /// A building upgrade finished.
    UpgradeFinished {
        /// The tick.
        tick: u64,
        /// The building.
        building: EntityId,
        /// The upgrade id.
        upgrade: u16,
    },
}

/// What [`World::enable_economy`] did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EconomyStart {
    /// The deposits the map's resources gave.
    pub deposits: usize,
}

/// The economy's state.
#[derive(Debug, Clone, Default)]
pub struct Economy {
    pub(crate) tables: Option<Arc<RtsTables>>,
    pub(crate) params: EconomyParams,
    pub(crate) deposits: Vec<Deposit>,
    pub(crate) workers: BTreeMap<u32, crate::gather::Worker>,
    pub(crate) sites: BTreeMap<u32, crate::construction::Site>,
    pub(crate) upgrades: BTreeMap<u32, crate::construction::Upgrades>,
    pub(crate) queues: BTreeMap<u32, crate::production::Queue>,
    pub(crate) rally: BTreeMap<u32, [f32; 2]>,
    pub(crate) refusals: BTreeMap<Refusal, u32>,
    pub(crate) events: Vec<EconomyEvent>,
    /// The kits a script handed over (`SF2-RTS-KITTRANSFER`): a kit is one-shot, so a second
    /// transfer of one of these names changes nothing.
    pub(crate) transferred: BTreeSet<String>,
    /// Figures spawned into a kit that nobody owns yet (`FigureRtsKitSpawn`): the next transfer of
    /// that kit gives them its player (`SF2-RTS-KITTRANSFER`).
    pub(crate) kit_spawns: BTreeMap<String, Vec<EntityId>>,
}

impl Economy {
    /// The state as words for [`World::state_hash`].
    pub(crate) fn words(&self) -> Vec<u64> {
        let mut out = vec![u64::from(self.tables.is_some())];
        for (index, node) in self.deposits.iter().enumerate() {
            if node.remaining != node.amount {
                out.extend([index as u64, u64::from(node.remaining)]);
            }
        }
        for (id, worker) in &self.workers {
            out.push(u64::from(*id));
            out.extend(worker.words());
        }
        for (id, site) in &self.sites {
            out.push(u64::from(*id));
            out.extend(site.words());
        }
        for (id, upgrades) in &self.upgrades {
            out.push(u64::from(*id));
            out.extend(upgrades.words());
        }
        for (id, queue) in &self.queues {
            out.push(u64::from(*id));
            out.extend(queue.words());
        }
        for (id, at) in &self.rally {
            out.push(u64::from(*id));
            out.extend(at.iter().map(|v| u64::from(v.to_bits())));
        }
        for (refusal, count) in &self.refusals {
            out.push(*refusal as u64);
            out.push(u64::from(*count));
        }
        for kit in &self.transferred {
            out.push(1);
            out.push(kit.len() as u64);
            out.extend(kit.bytes().map(u64::from));
        }
        for (kit, ids) in &self.kit_spawns {
            out.push(2);
            out.push(kit.len() as u64);
            out.extend(kit.bytes().map(u64::from));
            out.push(ids.len() as u64);
            out.extend(ids.iter().map(|id| u64::from(id.0)));
        }
        out
    }
}

/// Milliseconds to ticks, rounded to the nearest tick (the rounding the job constructors use,
/// `SF2-WORLD-TICK`).
pub(crate) fn ticks_of(ms: u32) -> u64 {
    (u64::from(ms) + u64::from(TICK_MS) / 2) / u64::from(TICK_MS)
}

pub(crate) fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl World {
    /// Turn the economy on (`SF2-WORLD-ECONOMY`): read the RTS tables from the stack and register
    /// the map's deposits. [`World::load`] calls this on every map; a second call on the same
    /// world changes nothing and reports the same start. Nothing is paid: a kit's goods reach a
    /// player by [`World::transfer_kit`] only (`src: 0x007E4A20 [decomp]`).
    pub fn enable_economy(&mut self, stack: &LayerStack) -> EconomyStart {
        if self.economy.tables.is_some() {
            return EconomyStart {
                deposits: self.economy.deposits.len(),
            };
        }
        let tables = Arc::new(RtsTables::from_stack(stack));
        let deposits: Vec<Deposit> = self
            .map_resources
            .iter()
            .filter_map(|(kind, at)| {
                let row = tables.resource(*kind)?;
                // Every node is a deposit; wood (kind 2) keeps its amount but is not gathered
                // (lead decision, `SF2-WORLD-ECONOMY`: nothing in Shadow Wars costs wood).
                (1..=5).contains(&row.goods).then_some(Deposit {
                    at: *at,
                    goods: row.goods,
                    amount: row.amount,
                    resource: row.id,
                    remaining: row.amount,
                })
            })
            .collect();
        let start = EconomyStart {
            deposits: deposits.len(),
        };
        self.economy.deposits = deposits;
        self.economy.tables = Some(tables);
        start
    }

    /// The map's kits (`SF2-SKIRMISH-KIT`): chunk `1004`'s goods records and the type-13 templates
    /// of chunks `1006`/`1007`.
    #[must_use]
    pub fn kits(&self) -> &crate::kits::Kits {
        &self.kits
    }

    /// `CScriptActionTransferPlayerkit{Player, PlayerKit}` (`src: 0x00A20560 [decomp]` ->
    /// `0x00863FC0` -> `0x007E4A20 [decomp]`, `SF2-RTS-KITTRANSFER`): hand the player every
    /// building and figure whose type-13 name equals `kit`, spawn the starting workers of each
    /// building's type-14 aspect (`src: 0x00853D10 [decomp]`), pay the kit's items into the
    /// player's stock and destroy the kit.
    ///
    /// `None` when the map has no kit of that name or a transfer already destroyed it - a kit is
    /// one-shot, and a second transfer changes nothing. `stack` is needed to build the worker
    /// figures; without it the ownership and the goods still change and no worker is spawned.
    pub fn transfer_kit(
        &mut self,
        stack: Option<&LayerStack>,
        player: &str,
        kit: &str,
    ) -> Option<crate::kits::KitTransfer> {
        if self.economy.transferred.contains(kit) {
            return None;
        }
        let source = self.kits.kit(kit)?;
        let activates = source.activates();
        let items = source.items().to_vec();
        let members: Vec<(EntityId, u16)> = source
            .members()
            .iter()
            .map(|member| (member.id(), member.workers()))
            .chain(
                self.economy
                    .kit_spawns
                    .get(kit)
                    .into_iter()
                    .flatten()
                    .map(|id| (*id, 0)),
            )
            .collect();
        let team = self.player_team(player);
        let mut out = crate::kits::KitTransfer::default();
        let mut spawns: Vec<(u32, [f32; 2])> = Vec::new();
        for (id, workers) in members {
            let Some(entity) = self.entity_mut(id) else {
                continue;
            };
            if !entity.alive {
                continue;
            }
            entity.owner = Some(player.to_owned());
            if team.is_some() {
                entity.team = team;
            }
            match entity.class {
                EntityClass::Building => {
                    out.buildings += 1;
                    if workers > 0 {
                        if let Some(worker) =
                            crate::kits::worker_of_building(u16::try_from(entity.kind).unwrap_or(0))
                        {
                            let at = [entity.position[0], entity.position[2]];
                            for _ in 0..workers {
                                spawns.push((worker, at));
                            }
                        }
                    }
                }
                EntityClass::Figure => out.figures += 1,
                _ => {}
            }
        }
        if let Some(stack) = stack {
            for (worker, at) in spawns {
                let spawn = Spawn {
                    unit: crate::world::UnitRef {
                        id: worker,
                        category: 2,
                    },
                    level: 1,
                    tag: None,
                    owner: Some(player),
                    at,
                };
                if self.spawn_figure(stack, spawn).is_some() {
                    out.workers += 1;
                }
            }
        }
        for (kind, value) in &items {
            self.inventory_mut()
                .transfer_good(player, i32::from(*kind), i32::from(*value));
        }
        out.goods = items;
        out.activates = activates;
        self.economy.kit_spawns.remove(kit);
        self.economy.transferred.insert(kit.to_owned());
        Some(out)
    }

    /// `FigureRtsKitSpawn`: a unit spawned **into** a kit, not onto the map - its owner is the kit
    /// until the kit is handed over (`SF2-RTS-KITTRANSFER`; `SpawnRTSUnits`' note "the kit into
    /// which the units are spawned and handed over immediately"). A name no kit record carries
    /// still takes the figure: the engine logs `PlayerKit not found!` and creates the unit
    /// without an owner (`SF2-SKIRMISH-KIT`).
    pub fn attach_to_kit(&mut self, kit: &str, figure: EntityId) {
        self.economy
            .kit_spawns
            .entry(kit.to_owned())
            .or_default()
            .push(figure);
    }

    /// Is the economy on?
    #[must_use]
    pub fn economy_enabled(&self) -> bool {
        self.economy.tables.is_some()
    }

    /// The economy's tables, `None` while it is off.
    #[must_use]
    pub fn rts_tables(&self) -> Option<&RtsTables> {
        self.economy.tables.as_deref()
    }

    /// The stand-in numbers.
    #[must_use]
    pub fn economy_params(&self) -> EconomyParams {
        self.economy.params
    }

    /// Change the stand-in numbers.
    pub fn set_economy_params(&mut self, params: EconomyParams) {
        self.economy.params = params;
    }

    /// How much of a goods kind a player holds (`SF2-RTS-GOODS`).
    #[must_use]
    pub fn goods(&self, player: &str, kind: u8) -> i64 {
        self.inventory().good(player, i32::from(kind))
    }

    /// The deposits the map gave the economy.
    #[must_use]
    pub fn deposits(&self) -> &[Deposit] {
        &self.economy.deposits
    }

    /// The counted reasons orders were refused.
    #[must_use]
    pub fn economy_refusals(&self) -> &BTreeMap<Refusal, u32> {
        &self.economy.refusals
    }

    /// Take the events since the last call.
    pub fn take_economy_events(&mut self) -> Vec<EconomyEvent> {
        std::mem::take(&mut self.economy.events)
    }

    /// Is the building entity finished (not under construction)? `false` for anything that is not a
    /// living RTS building.
    #[must_use]
    pub fn building_complete(&self, building: EntityId) -> bool {
        self.entity(building)
            .is_some_and(|e| e.alive && e.class == EntityClass::Building && e.rts)
            && !self.economy.sites.contains_key(&building.0)
    }

    /// The construction progress of a building under construction, in milliseconds of work done
    /// and the total.
    #[must_use]
    pub fn construction_progress(&self, building: EntityId) -> Option<(u32, u32)> {
        let site = self.economy.sites.get(&building.0)?;
        Some((site.progress_ms, site.total_ms))
    }

    /// `BuildingDestroy{Tag}` (`CScriptActionKillBuilding`, Execute `0x008650F0 [decomp]`): the
    /// engine applies a lethal damage amount to every living building carrying the tag (320,000
    /// of damage type 3, `0x0080AC80(3, 320000.0)`), through the same receive routine a blow
    /// takes ([`World::damage_building`]). A building with no health in the database (a world
    /// without rows) is destroyed outright. `false` for anything that is not a living building.
    pub fn destroy_building(&mut self, building: EntityId) -> bool {
        if self.building_health(building).is_some() {
            self.damage_building(None, building, &[crate::building_hp::DESTROY_DAMAGE]);
            return !self.entity(building).is_some_and(|e| e.alive);
        }
        self.destroy_by(building, None)
    }

    /// The units waiting in a building's queue, head first.
    #[must_use]
    pub fn queued_units(&self, building: EntityId) -> Vec<u32> {
        self.economy
            .queues
            .get(&building.0)
            .map_or_else(Vec::new, |queue| {
                queue.entries.iter().map(|entry| entry.unit).collect()
            })
    }

    /// The upgrade ids a building has finished.
    #[must_use]
    pub fn upgrades_done(&self, building: EntityId) -> Vec<u16> {
        self.economy
            .upgrades
            .get(&building.0)
            .map_or_else(Vec::new, |upgrades| upgrades.done.clone())
    }

    /// A building's rally point, when it has one.
    #[must_use]
    pub fn rally_point(&self, building: EntityId) -> Option<[f32; 2]> {
        self.economy.rally.get(&building.0).copied()
    }

    /// The counters of a player (`SF2-RTS-POP`).
    #[must_use]
    pub fn population(&self, player: &str) -> Population {
        let mut pop = Population::default();
        let Some(tables) = self.economy.tables.as_deref() else {
            return pop;
        };
        for entity in &self.entities {
            if !entity.alive || entity.owner.as_deref() != Some(player) {
                continue;
            }
            match entity.class {
                EntityClass::Building if entity.rts => {
                    if self.economy.sites.contains_key(&entity.id.0) {
                        continue;
                    }
                    if let Some(info) = tables.building(u16::try_from(entity.kind).unwrap_or(0)) {
                        pop.limit += u32::from(info.unit_limit);
                        let done = self.upgrades_done(entity.id);
                        pop.limit += info
                            .upgrades
                            .iter()
                            .filter(|upgrade| done.contains(&upgrade.id))
                            .map(|upgrade| u32::from(upgrade.limit_bonus))
                            .sum::<u32>();
                    }
                }
                EntityClass::Figure => {
                    let Some(unit) = entity.unit.filter(|unit| unit.category == 2) else {
                        continue;
                    };
                    if self.figure_phase(entity.id) != Phase::Alive {
                        continue;
                    }
                    if goods::is_worker(unit.id) {
                        pop.workers += 1;
                    } else if let Some(info) = tables.unit(unit.id) {
                        pop.used += u32::from(info.pop_cost);
                    }
                }
                _ => {}
            }
        }
        for (building, queue) in &self.economy.queues {
            let owned = self
                .entity(EntityId(*building))
                .is_some_and(|e| e.owner.as_deref() == Some(player));
            if !owned {
                continue;
            }
            for entry in &queue.entries {
                if goods::is_worker(entry.unit) {
                    pop.queued_workers += 1;
                } else if let Some(info) = tables.unit(entry.unit) {
                    pop.queued += u32::from(info.pop_cost);
                }
            }
        }
        pop
    }

    pub(crate) fn refuse(&mut self, why: Refusal) {
        *self.economy.refusals.entry(why).or_insert(0) += 1;
    }

    /// The owner of a living entity.
    pub(crate) fn owner_of(&self, id: EntityId) -> Option<String> {
        let entity: &Entity = self.entity(id)?;
        entity.alive.then(|| entity.owner.clone()).flatten()
    }

    /// Does the player hold every goods kind of the cost list (repeated entries added)?
    pub(crate) fn can_afford(&self, player: &str, costs: &[(u8, u16)]) -> bool {
        goods::totals(costs)
            .iter()
            .all(|(kind, amount)| self.goods(player, *kind) >= *amount)
    }

    /// Take a cost list out of a player's stock (the caller checked [`Self::can_afford`]).
    pub(crate) fn pay(&mut self, player: &str, costs: &[(u8, u16)]) {
        for (kind, amount) in goods::totals(costs) {
            let amount = i32::try_from(amount).unwrap_or(i32::MAX);
            self.inventory_mut()
                .transfer_good(player, i32::from(kind), -amount);
        }
    }

    pub(crate) fn economy_command(&mut self, command: Command) {
        if self.economy.tables.is_none() {
            self.refuse(Refusal::NotEnabled);
            return;
        }
        match command {
            Command::Gather { worker, deposit } => self.order_gather(worker, deposit),
            Command::PlaceBuilding {
                player,
                building,
                at,
                builder,
            } => self.place_building(&player, building, at, builder),
            Command::Build { worker, site } => self.order_build(worker, site),
            Command::Train { building, unit } => self.train(building, unit),
            Command::Upgrade { building, upgrade } => self.start_upgrade(building, upgrade),
            Command::SetRally { building, at } => match (self.owner_of(building), at) {
                (None, _) => self.refuse(Refusal::BadEntity),
                (Some(_), Some(at)) => {
                    self.economy.rally.insert(building.0, at);
                }
                (Some(_), None) => {
                    self.economy.rally.remove(&building.0);
                }
            },
            _ => {}
        }
    }

    pub(crate) fn step_economy(&mut self) {
        if self.economy.tables.is_none() {
            return;
        }
        self.step_construction();
        self.step_workers();
        self.step_production();
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(EconomyParams { carry });
crate::codec::codec_struct!(Deposit {
    at,
    goods,
    amount,
    resource,
    remaining
});
crate::codec::codec_enum!(Refusal {
    0 => NotEnabled {}, 1 => BadEntity {}, 2 => NotOwner {}, 3 => NotWorker {},
    4 => BadDeposit {}, 5 => NoDeliveryBuilding {}, 6 => Unreachable {}, 7 => NoSuchBuilding {},
    8 => BadSite {}, 9 => CannotAfford {}, 10 => NotComplete {}, 11 => NoSuchUnit {},
    12 => NotTrainedHere {}, 13 => QueueFull {}, 14 => PopulationCap {}, 15 => WorkerCap {},
    16 => TitanExists {}, 17 => NoSuchUpgrade {}, 18 => UpgradeBusy {},
    19 => MissingRequirement {}, 20 => NoBuildArea {}, 21 => SiteOccupied {},
});
crate::codec::codec_enum!(EconomyEvent {
    0 => Delivered { tick: tick, worker: worker, goods: goods, amount: amount },
    1 => BuildingFinished { tick: tick, building: building, id: id },
    2 => UnitTrained { tick: tick, building: building, figure: figure, unit: unit },
    3 => UpgradeFinished { tick: tick, building: building, upgrade: upgrade },
});

/// The tables are not saved: they are a pure reading of the layer stack, and the loader rebuilds
/// them (`SF2-SAVE-REBUILD`). Whether the economy was on is saved beside this value.
impl crate::codec::Codec for Economy {
    fn put(&self, w: &mut crate::codec::Writer) {
        let Self {
            tables: _,
            params,
            deposits,
            workers,
            sites,
            upgrades,
            queues,
            rally,
            refusals,
            events,
            transferred,
            kit_spawns,
        } = self;
        w.put(params);
        w.put(deposits);
        w.put(workers);
        w.put(sites);
        w.put(upgrades);
        w.put(queues);
        w.put(rally);
        w.put(refusals);
        w.put(events);
        w.put(transferred);
        w.put(kit_spawns);
    }
    fn get(r: &mut crate::codec::Reader<'_>) -> Result<Self, crate::codec::CodecError> {
        Ok(Self {
            tables: None,
            params: r.get()?,
            deposits: r.get()?,
            workers: r.get()?,
            sites: r.get()?,
            upgrades: r.get()?,
            queues: r.get()?,
            rally: r.get()?,
            refusals: r.get()?,
            events: r.get()?,
            transferred: r.get()?,
            kit_spawns: r.get()?,
        })
    }
}
