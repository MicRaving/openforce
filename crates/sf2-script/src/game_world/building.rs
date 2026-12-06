// SPDX-License-Identifier: GPL-3.0-or-later
//! `BuildingDestroy{Tag}` (`SF2-SCRIPT-CMD-KILLBUILDING`): a building is destroyed at once.
//!
//! The definition (`gdsactionsspawn.lua`, bind site `0x009CE9C4 [surface]`) builds
//! `CScriptActionKillBuilding(string tag)`; Execute `0x00A20970 [decomp]` passes the tag string to
//! `0x008650F0 [decomp]`, which walks every entity carrying the tag and takes only class 2 (a
//! building), tests that it is alive and owned, and applies a lethal damage amount - `0x0080AC80(3,
//! 320000.0)`, damage class 1, i.e. the building's health is emptied rather than the record
//! removed. `0x009CC990` is the class's constructor, `0x009CD9C0` its vtable, and the row's
//! command name is `BuildingDestroy`.
//!
//! The world applies that amount through the building's own receive routine
//! (`sf2_game::World::destroy_tagged_buildings`, `SF2-RULES-G-BUILDINGDEATH`): what the building
//! was building or training is dropped. A tag carried by figures only changes nothing.

use crate::arg::Arg;

use super::GameWorld;

impl GameWorld {
    /// `BuildingDestroy{Tag}` (`CScriptActionKillBuilding`, Execute `0x00A20970` → `0x008650F0
    /// [decomp]`): every living building carrying the tag is destroyed.
    pub(crate) fn kill_building(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        self.world.destroy_tagged_buildings(tag);
    }
}
