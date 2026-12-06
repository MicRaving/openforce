// SPDX-License-Identifier: GPL-3.0-or-later
//! Follow orders (`SF2-WORLD-FOLLOW`): `FigureFollowEntity{Tag, TargetTag}` puts every figure
//! carrying the tag on the figure carrying the target tag, and `FigureIsFollowing{Tag, TargetTag}`
//! asks whether it still is.
//!
//! `src: 0x00A20BF0 [decomp]` (the action's execute) reads the target tag, requires a living
//! figure (`class word 1`) and gives the followers a follow order on it
//! (`0x008651C0 [decomp]`: the target resolves through the one-entity lookup, then every figure
//! carrying the follower tag is ordered onto it). The condition's evaluate `0x00A0A4C0 [decomp]`
//! hands the two tags to the game interface's `+0x28` query (`0x00983C30 [decomp]`): *does that
//! figure follow that one* — i.e. the answer is the running follow order, not a position.
//!
//! The follow order is kept per figure here and the walk after the target is re-issued when it
//! moves further than [`REPATH_DISTANCE`], the same threshold the job machine's own approach
//! uses (`crates/sf2-game/src/jobs.rs`). The engine's own follow job re-paths inside its job;
//! OpenForce's stands on a `Goto` chain (`SF2-WORLD-JOBS`). Any other order (`Stop`, a walk, an
//! attack, a teleport) replaces it, as a job replaces a job.

use std::collections::BTreeMap;

use crate::chain::ChainKind;
use crate::job::Cancel;
use crate::world::{EntityId, World};

/// A followed target that moved this far (world units) makes the follower walk after it again.
/// OpenForce's own threshold: the same one the job machine uses for a followed approach.
pub const REPATH_DISTANCE: f32 = 1.5;

/// One follow order: whom the figure follows and the point its last walk aimed at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FollowOrder {
    /// The followed figure.
    pub target: EntityId,
    /// The target's position when the walk was last issued, `[x, z]`.
    pub dest: [f32; 2],
}

/// Every follow order of a world, by follower.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FollowOrders {
    orders: BTreeMap<EntityId, FollowOrder>,
}

impl FollowOrders {
    /// The order a figure carries.
    #[must_use]
    pub fn get(&self, follower: EntityId) -> Option<&FollowOrder> {
        self.orders.get(&follower)
    }

    /// Every order, follower first, in follower order.
    pub fn iter(&self) -> impl Iterator<Item = (EntityId, &FollowOrder)> + '_ {
        self.orders
            .iter()
            .map(|(follower, order)| (*follower, order))
    }

    /// How many figures follow another.
    #[must_use]
    pub fn len(&self) -> usize {
        self.orders.len()
    }

    /// Are there no follow orders?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.orders.is_empty()
    }

    /// Drop one figure's order; `true` when it had one.
    pub fn remove(&mut self, follower: EntityId) -> bool {
        self.orders.remove(&follower).is_some()
    }

    /// Drop every order of a figure that is gone or no longer following.
    pub fn retain_living(&mut self, world: &World) {
        self.orders.retain(|follower, order| {
            world.is_live_figure(*follower) && world.is_live_figure(order.target)
        });
    }
}

impl World {
    /// `FigureFollowEntity`: `follower` follows `target` (`src: 0x00A20BF0` -> `0x008651C0
    /// [decomp]`). Both must be living figures and not the same one; the walk to the target's
    /// position starts at once. `false` when the order is not given.
    pub fn order_follow(&mut self, follower: EntityId, target: EntityId) -> bool {
        if follower == target || !self.is_live_figure(follower) || !self.is_live_figure(target) {
            return false;
        }
        let Some(at) = self.xz(target) else {
            return false;
        };
        self.follow
            .orders
            .insert(follower, FollowOrder { target, dest: at });
        self.walk_after(follower, at);
        true
    }

    /// The figure this one follows, if any.
    #[must_use]
    pub fn follow_target(&self, follower: EntityId) -> Option<EntityId> {
        self.follow.get(follower).map(|order| order.target)
    }

    /// Does `follower` follow `target`?
    #[must_use]
    pub fn is_following(&self, follower: EntityId, target: EntityId) -> bool {
        self.follow_target(follower) == Some(target)
    }

    /// The figures that follow a target, in follower order.
    #[must_use]
    pub fn followers_of(&self, target: EntityId) -> Vec<EntityId> {
        self.follow
            .iter()
            .filter(|(_, order)| order.target == target)
            .map(|(follower, _)| follower)
            .collect()
    }

    /// Drop a figure's follow order (a new order, a stop or a teleport replaces the job). `true`
    /// when it had one.
    pub fn stop_follow(&mut self, follower: EntityId) -> bool {
        self.follow.remove(follower)
    }

    /// Every follow order, follower first.
    #[must_use]
    pub fn follow_orders(&self) -> &FollowOrders {
        &self.follow
    }

    /// The walk of a follow order, without dropping the order it belongs to.
    fn walk_after(&mut self, follower: EntityId, at: [f32; 2]) {
        self.with_jobs(follower, |world, fj| {
            world.add_chain(follower, fj, ChainKind::Goto { dest: at }, Cancel::Soft);
        });
    }

    /// One tick of the follow orders: a follower whose target moved further than
    /// [`REPATH_DISTANCE`] walks after it again; an order whose follower or target is gone is
    /// dropped.
    pub(crate) fn step_follow(&mut self) {
        let orders: Vec<(EntityId, FollowOrder)> = self
            .follow
            .iter()
            .map(|(follower, order)| (follower, *order))
            .collect();
        for (follower, order) in orders {
            if !self.is_live_figure(follower) || !self.is_live_figure(order.target) {
                self.follow.remove(follower);
                continue;
            }
            let Some(at) = self.xz(order.target) else {
                continue;
            };
            let moved = (at[0] - order.dest[0]).hypot(at[1] - order.dest[1]);
            if moved > REPATH_DISTANCE {
                if let Some(entry) = self.follow.orders.get_mut(&follower) {
                    entry.dest = at;
                }
                self.walk_after(follower, at);
            }
        }
    }
}

// The save format's encodings (`SF2-SAVE-WORLD`).
crate::codec::codec_struct!(FollowOrder { target, dest });
crate::codec::codec_struct!(FollowOrders { orders });

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use crate::codec::{Reader, Writer};

    use super::*;

    #[test]
    fn the_orders_round_trip_through_the_save_encoding() {
        let mut orders = FollowOrders::default();
        orders.orders.insert(
            EntityId(3),
            FollowOrder {
                target: EntityId(9),
                dest: [10.5, -2.25],
            },
        );
        let mut writer = Writer::new();
        writer.put(&orders);
        let bytes = writer.finish();
        let mut reader = Reader::new(&bytes);
        let back =
            <FollowOrders as crate::codec::Codec>::get(&mut reader).expect("the orders read back");
        assert_eq!(back, orders);
        assert_eq!(reader.remaining(), 0);
    }

    #[test]
    fn an_order_remembers_whom_it_follows() {
        let mut orders = FollowOrders::default();
        orders.orders.insert(
            EntityId(1),
            FollowOrder {
                target: EntityId(2),
                dest: [0.0, 0.0],
            },
        );
        assert_eq!(orders.get(EntityId(1)).map(|o| o.target), Some(EntityId(2)));
        assert!(orders.get(EntityId(2)).is_none());
        assert_eq!(orders.len(), 1);
        assert!(orders.remove(EntityId(1)));
        assert!(!orders.remove(EntityId(1)));
        assert!(orders.is_empty());
    }
}
