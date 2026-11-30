// SPDX-License-Identifier: GPL-3.0-or-later
//! What T-001 says about the economy chains (RTS-01-23..-28): its player built a woodcutter's
//! hut, a quarry, a mine, a hunting lodge, a small headquarters, a tower and a forge, and no
//! farm, fishery, food store, sawmill, smelter, breeder, collector or shrine. So no owner-1
//! figure ever enters a job of those chains, and every gatherer's walk home goes to its own
//! building or the monument (job 27 / 36 / 45, never the refinery walks 93 / 72 / 49): the
//! detour needs a refinery within 25 (0x006D97D0), and there was none. The chains themselves are
//! checked on Greyfell by `rts_economy.rs`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::replay_ticks;
use sf_game::rts::economy::{is_economy_job, jobs};

#[test]
fn t001_staffs_none_of_the_economy_chains() {
    let mut seen: BTreeMap<u16, u32> = BTreeMap::new();
    let mut homes: BTreeMap<u16, BTreeSet<(u16, u16)>> = BTreeMap::new();
    let found = replay_ticks("T-001", |view| {
        for (index, f) in view.changed {
            if f.owner != 1 || f.unit_id != 0 {
                continue;
            }
            let id = f.job.id;
            let entered = view.before.get(index).is_none_or(|b| b.job.id != id);
            if !entered {
                continue;
            }
            if is_economy_job(id)
                || [
                    jobs::WOOD_WALK_TO_STORE,
                    jobs::STONE_WALK_TO_STORE,
                    jobs::MINER_WALK_TO_STORE,
                ]
                .contains(&id)
            {
                *seen.entry(id.0).or_default() += 1;
            }
            // An employed gatherer's walk home (its target stays the object it worked; the walk
            // goes to its building's door, 0x006F1EF0).
            if matches!(id.0, 27 | 36 | 45) && f.job.task != 2 {
                homes.entry(f.building).or_default().insert(f.job.walk_to);
            }
        }
    });
    if !found {
        println!("skip: T-001 absent");
        return;
    }
    println!("economy jobs entered: {seen:?}; home walks by building: {homes:?}");
    assert!(seen.is_empty(), "T-001 has no economy job: {seen:?}");
    assert!(!homes.is_empty(), "the employed gatherers walk home");
    for (building, cells) in &homes {
        assert_eq!(
            cells.len(),
            1,
            "building {building}'s workers all walk to its door"
        );
    }
}
