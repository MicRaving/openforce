// SPDX-License-Identifier: GPL-3.0-or-later
//! Workers: the collect chain (`SF2-RTS-WORKER`, `SF2-RTS-COLLECT`).
//!
//! The chain is *walk to the deposit, collect, carry the goods to a building of the owner,
//! deliver, repeat*. The walks are the job machine's own Goto chains; the collect job's work value
//! (+10 a tick, ends once it passes 99, `src: 0x008C2040 [decomp]`) and the construction work run
//! here, beside the machine, because the machine's job list has no collect or build job yet.
//!
//! A successful collect takes [`crate::economy::EconomyParams::carry`] (10) off the node
//! (`src: 0x00870E1B`, `0x0081F8B0 [decomp]`) and a node with nothing left is gone; the delivery
//! brings the same 10 (`src: 0x00870AA0 [decomp]`; the player's +20 % flag per goods kind,
//! `0x007DE030`, and the computer player's percentage are not modelled).
//!
//! Stand-ins (each stated where used): the building a delivery goes to (the nearest
//! finished building of the owner; the engine looks one up by the resource kind,
//! `src: 0x00825180 [decomp]`, unread), and a worker's reach (5.0, the engine's own walk-goal
//! distance of the deliver-target search, `src: 0x008703C0 [decomp]`).

use crate::chain::ChainTag;
use crate::economy::{distance, EconomyEvent, Refusal};
use crate::goods;
use crate::world::{EntityClass, EntityId, World};

/// The distance at which a walk to a deposit or a building counts as arrived: the deliver-target
/// search starts its walk "within 5.0" of the goal (`src: 0x008703C0 [decomp]`,
/// `SF2-RTS-COLLECT`).
pub const WORK_REACH: f32 = 5.0;

/// The collect job adds this to its work value every tick (`src: 0x008C2040 [decomp]`).
pub const WORK_PER_TICK: u16 = 10;

/// The collect job ends once its work value passes this (`src: 0x008C2040 [decomp]`).
pub const WORK_DONE_ABOVE: u16 = 99;

/// Goto orders a worker may issue in one phase before the walk counts as lost: a walk that ends
/// short of its goal is re-ordered, a blocked one cannot be re-ordered forever (**OpenForce's
/// own** bound).
const MAX_ORDERS: u32 = 8;

/// What a worker is doing.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Task {
    Idle,
    Gather { deposit: usize, phase: GatherPhase },
    Build { site: u32, phase: BuildPhase },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum GatherPhase {
    ToDeposit,
    Collect { work: u16 },
    ToStore { store: u32, goods: u8, amount: u16 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BuildPhase {
    ToSite,
    Working,
}

/// One worker's state.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Worker {
    pub(crate) task: Task,
    orders: u32,
    goto: Option<[f32; 2]>,
}

impl Worker {
    pub(crate) fn new(task: Task) -> Self {
        Self {
            task,
            orders: 0,
            goto: None,
        }
    }

    pub(crate) fn words(&self) -> Vec<u64> {
        let mut out = Vec::new();
        match &self.task {
            Task::Idle => out.push(0),
            Task::Gather { deposit, phase } => {
                out.extend([1, *deposit as u64]);
                match phase {
                    GatherPhase::ToDeposit => out.push(0),
                    GatherPhase::Collect { work } => out.extend([1, u64::from(*work)]),
                    GatherPhase::ToStore {
                        store,
                        goods,
                        amount,
                    } => out.extend([2, u64::from(*store), u64::from(*goods), u64::from(*amount)]),
                }
            }
            Task::Build { site, phase } => {
                out.extend([2, u64::from(*site), *phase as u64]);
            }
        }
        out.push(u64::from(self.orders));
        out
    }

    fn phase_changed(&mut self) {
        self.orders = 0;
        self.goto = None;
    }
}

enum Walk {
    Arrived,
    Walking,
    Lost,
}

impl World {
    /// Is this a living worker of the economy (a unit of `SF2-RTS-WORKER`, RTS table)?
    fn is_worker_figure(&self, id: EntityId) -> bool {
        self.is_live_figure(id)
            && self
                .entity(id)
                .and_then(|e| e.unit)
                .is_some_and(|unit| unit.category == 2 && goods::is_worker(unit.id))
    }

    /// The `Gather` order.
    pub(crate) fn order_gather(&mut self, worker: EntityId, deposit: usize) {
        if !self.is_worker_figure(worker) {
            self.refuse(Refusal::NotWorker);
            return;
        }
        let Some(spot) = self.economy.deposits.get(deposit) else {
            self.refuse(Refusal::BadDeposit);
            return;
        };
        // A node whose kind the HUD does not gather (wood, kind 2) accepts no worker: nothing in
        // Shadow Wars costs wood (lead decision, `SF2-WORLD-ECONOMY`). An emptied node is gone.
        if !goods::LABELLED.contains(&spot.goods) || spot.remaining == 0 {
            self.refuse(Refusal::BadDeposit);
            return;
        }
        self.economy.workers.insert(
            worker.0,
            Worker::new(Task::Gather {
                deposit,
                phase: GatherPhase::ToDeposit,
            }),
        );
    }

    /// Walk a worker to `dest` and say whether it is there (`WORK_REACH`). A worker that arrived
    /// has its walk stopped; a walk the machine ended short of the goal is ordered again, up to
    /// [`MAX_ORDERS`] times per phase.
    fn walk_to(&mut self, id: EntityId, worker: &mut Worker, dest: [f32; 2]) -> Walk {
        let Some(at) = self.xz(id) else {
            return Walk::Lost;
        };
        let walking = self.chains_of(id).first() == Some(&ChainTag::Goto);
        if distance(at, dest) <= WORK_REACH {
            if walking {
                self.order_stop(id);
            }
            return Walk::Arrived;
        }
        if walking && worker.goto == Some(dest) {
            return Walk::Walking;
        }
        if worker.orders >= MAX_ORDERS {
            return Walk::Lost;
        }
        worker.orders += 1;
        worker.goto = Some(dest);
        self.order_goto(id, dest);
        Walk::Walking
    }

    /// The nearest finished building of `player` to `from`: the **stand-in** delivery target.
    fn delivery_building(&self, player: &str, from: [f32; 2]) -> Option<EntityId> {
        self.entities
            .iter()
            .filter(|e| {
                e.alive
                    && e.class == EntityClass::Building
                    && e.rts
                    && e.owner.as_deref() == Some(player)
                    && !self.economy.sites.contains_key(&e.id.0)
            })
            .map(|e| (distance(from, [e.position[0], e.position[2]]), e.id))
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, id)| id)
    }

    pub(crate) fn step_workers(&mut self) {
        let ids: Vec<u32> = self.economy.workers.keys().copied().collect();
        for raw in ids {
            let id = EntityId(raw);
            let Some(mut worker) = self.economy.workers.remove(&raw) else {
                continue;
            };
            if !self.is_live_figure(id) {
                continue;
            }
            self.step_worker(id, &mut worker);
            if worker.task != Task::Idle {
                self.economy.workers.insert(raw, worker);
            }
        }
    }

    fn step_worker(&mut self, id: EntityId, worker: &mut Worker) {
        match worker.task.clone() {
            Task::Idle => {}
            Task::Gather { deposit, phase } => self.step_gather(id, worker, deposit, phase),
            Task::Build { site, phase } => self.step_build(id, worker, site, phase),
        }
    }

    fn step_gather(
        &mut self,
        id: EntityId,
        worker: &mut Worker,
        deposit: usize,
        phase: GatherPhase,
    ) {
        let Some(spot) = self.economy.deposits.get(deposit).copied() else {
            worker.task = Task::Idle;
            return;
        };
        let Some(owner) = self.owner_of(id) else {
            worker.task = Task::Idle;
            return;
        };
        if spot.remaining == 0 && !matches!(phase, GatherPhase::ToStore { .. }) {
            // The node is gone before this worker collected from it (**stand-in:** what the
            // engine's chain picks next is unread).
            worker.task = Task::Idle;
            return;
        }
        match phase {
            GatherPhase::ToDeposit => match self.walk_to(id, worker, spot.at) {
                Walk::Arrived => {
                    worker.phase_changed();
                    worker.task = Task::Gather {
                        deposit,
                        phase: GatherPhase::Collect { work: 0 },
                    };
                }
                Walk::Walking => {}
                Walk::Lost => {
                    self.refuse(Refusal::Unreachable);
                    worker.task = Task::Idle;
                }
            },
            GatherPhase::Collect { work } => {
                let work = work + WORK_PER_TICK;
                if work > WORK_DONE_ABOVE {
                    let from = self.xz(id).unwrap_or(spot.at);
                    let Some(store) = self.delivery_building(&owner, from) else {
                        self.refuse(Refusal::NoDeliveryBuilding);
                        worker.task = Task::Idle;
                        return;
                    };
                    let carry = self.economy.params.carry;
                    if let Some(node) = self.economy.deposits.get_mut(deposit) {
                        node.remaining = node.remaining.saturating_sub(carry);
                    }
                    worker.phase_changed();
                    worker.task = Task::Gather {
                        deposit,
                        phase: GatherPhase::ToStore {
                            store: store.0,
                            goods: spot.goods,
                            amount: carry,
                        },
                    };
                } else {
                    worker.task = Task::Gather {
                        deposit,
                        phase: GatherPhase::Collect { work },
                    };
                }
            }
            GatherPhase::ToStore {
                store,
                goods,
                amount,
            } => {
                let store_id = EntityId(store);
                let Some(dest) = self
                    .entity(store_id)
                    .filter(|e| e.alive)
                    .map(|e| [e.position[0], e.position[2]])
                else {
                    // The building is gone: pick another, or give the trip up.
                    let from = self.xz(id).unwrap_or(spot.at);
                    match self.delivery_building(&owner, from) {
                        Some(next) => {
                            worker.phase_changed();
                            worker.task = Task::Gather {
                                deposit,
                                phase: GatherPhase::ToStore {
                                    store: next.0,
                                    goods,
                                    amount,
                                },
                            };
                        }
                        None => {
                            self.refuse(Refusal::NoDeliveryBuilding);
                            worker.task = Task::Idle;
                        }
                    }
                    return;
                };
                match self.walk_to(id, worker, dest) {
                    Walk::Arrived => {
                        self.inventory_mut().transfer_good(
                            &owner,
                            i32::from(goods),
                            i32::from(amount),
                        );
                        let tick = self.tick;
                        self.economy.events.push(EconomyEvent::Delivered {
                            tick,
                            worker: id,
                            goods,
                            amount,
                        });
                        worker.phase_changed();
                        worker.task = Task::Gather {
                            deposit,
                            phase: GatherPhase::ToDeposit,
                        };
                    }
                    Walk::Walking => {}
                    Walk::Lost => {
                        self.refuse(Refusal::Unreachable);
                        worker.task = Task::Idle;
                    }
                }
            }
        }
    }

    /// The construction half of a worker's step (`crate::construction` owns the site state).
    fn step_build(&mut self, id: EntityId, worker: &mut Worker, site: u32, phase: BuildPhase) {
        let Some(dest) = self
            .entity(EntityId(site))
            .filter(|e| e.alive)
            .filter(|_| self.economy.sites.contains_key(&site))
            .map(|e| [e.position[0], e.position[2]])
        else {
            // Finished (or gone): the builder is free.
            worker.task = Task::Idle;
            return;
        };
        match phase {
            BuildPhase::ToSite => match self.walk_to(id, worker, dest) {
                Walk::Arrived => {
                    worker.phase_changed();
                    worker.task = Task::Build {
                        site,
                        phase: BuildPhase::Working,
                    };
                }
                Walk::Walking => {}
                Walk::Lost => {
                    self.refuse(Refusal::Unreachable);
                    worker.task = Task::Idle;
                }
            },
            BuildPhase::Working => {
                let near = self
                    .xz(id)
                    .is_some_and(|at| distance(at, dest) <= WORK_REACH);
                if near {
                    self.work_on_site(site);
                } else {
                    worker.phase_changed();
                    worker.task = Task::Build {
                        site,
                        phase: BuildPhase::ToSite,
                    };
                }
            }
        }
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_enum!(Task {
    0 => Idle {},
    1 => Gather { deposit: deposit, phase: phase },
    2 => Build { site: site, phase: phase },
});
crate::codec::codec_enum!(GatherPhase {
    0 => ToDeposit {},
    1 => Collect { work: work },
    2 => ToStore { store: store, goods: goods, amount: amount },
});
crate::codec::codec_enum!(BuildPhase { 0 => ToSite {}, 1 => Working {} });
crate::codec::codec_struct!(Worker { task, orders, goto });

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_collect_job_takes_ten_ticks() {
        // `src: 0x008C2040`: +10 a tick, over once it passes 99 -> the 10th tick ends it.
        let mut work = 0;
        let mut ticks = 0;
        while work <= WORK_DONE_ABOVE {
            work += WORK_PER_TICK;
            ticks += 1;
        }
        assert_eq!(ticks, 10);
    }
}
