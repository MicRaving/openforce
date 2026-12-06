// SPDX-License-Identifier: GPL-3.0-or-later
//! The follow pair (`SF2-SCRIPT-CMD-FOLLOW`): `FigureFollowEntity{Tag, TargetTag}` and
//! `FigureIsFollowing{Tag, TargetTag}`.
//!
//! `src: 0x00A20BF0 [decomp]` (the action's execute) hands the two tags to `0x008651C0 [decomp]`:
//! the target must resolve to a living figure, and every figure carrying the follower tag is
//! ordered onto it. `src: 0x00A0A4C0 [decomp]` (the condition's evaluate) asks the game interface's
//! `+0x28` query (`0x00983C30 [decomp]`) *does that figure follow that one* with the same two tags;
//! the answer is the running follow order the world keeps (`SF2-WORLD-FOLLOW`), not a point.
//!
//! The tutorial's own note (`sf2tutstate`) is why the walk order keeps the **followed tag**: the
//! condition must be answerable after the follower arrives, so the order is recorded with the tag as
//! its target (`WalkOrder.target`) and the world keeps the pair until another order replaces it.

use crate::arg::Arg;

use super::{GameWorld, WalkOrder, WalkTarget};

impl GameWorld {
    /// `FigureFollowEntity{Tag, TargetTag}`: every living figure carrying the tag follows the first
    /// living figure carrying the target tag (`src: 0x00A20BF0` -> `0x008651C0 [decomp]`). A target
    /// that is no living figure changes nothing; the order is kept as a walk order whose target is
    /// the followed **tag**.
    pub(crate) fn figure_follow(&mut self, args: &[Arg]) {
        let (Some(tag), Some(target_tag)) = (
            args.first().and_then(Arg::as_str),
            args.get(1).and_then(Arg::as_str),
        ) else {
            return;
        };
        let Some(target) = self.living_figures(target_tag).first().copied() else {
            return;
        };
        let followers = self.living_figures(tag);
        if followers.is_empty() {
            return;
        }
        for follower in &followers {
            self.world.order_follow(*follower, target);
        }
        self.orders.push(WalkOrder {
            tag: tag.to_string(),
            // The follow is not one of the walk modes (`ktWalkMode*` 1..5, `GdsparamsEnums.lua`):
            // the record keeps the followed tag, and the world keeps the pair.
            mode: FOLLOW_MODE,
            run: true,
            cutscene: false,
            target: WalkTarget::Tag(target_tag.to_string()),
        });
    }

    /// `FigureIsFollowing{Tag, TargetTag}`: a living figure carrying the tag follows a living
    /// figure carrying the target tag (`src: 0x00A0A4C0` -> `0x00983C30 [decomp]`).
    pub(crate) fn figure_is_following(&self, args: &[Arg]) -> bool {
        let (Some(tag), Some(target_tag)) = (
            args.first().and_then(Arg::as_str),
            args.get(1).and_then(Arg::as_str),
        ) else {
            return false;
        };
        let targets = self.living_figures(target_tag);
        if targets.is_empty() {
            return false;
        }
        self.living_figures(tag).iter().any(|follower| {
            self.world
                .follow_target(*follower)
                .is_some_and(|target| targets.contains(&target))
        })
    }
}

/// The walk mode a follow order is recorded under: none of `ktWalkMode*` is a follow
/// (`GdsparamsEnums.lua`), so a follow order keeps the normal walk's word and its own target form.
pub const FOLLOW_MODE: i32 = 1;
