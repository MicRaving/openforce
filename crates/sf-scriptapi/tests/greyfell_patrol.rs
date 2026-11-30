// SPDX-License-Identifier: GPL-3.0-or-later
//! Greyfell's guards (clan 24 "Patrulljen": `script/p63/Ai.lua` gives it the Nomadic goal over
//! `NomadicRange = {x1 = 390, y1 = 160, x2 = 460, y2 = 318}`) stroll the city, not the land beyond
//! its walls (owner 2026-11-22, O5-3; AI-01-09, SCRIPT-01-86).
//!
//! The map's scripts and the strategy AI run headless for 3000 ticks with the avatar inside the
//! city. The range is read from the world's goal (which took it from `Ai.lua`), never typed here:
//! every clan figure must keep walking (the earlier "no clan 24 figure moved" doubt) and must stay
//! inside that range, widened by the stroll's own nudge radius (a target the mirror leaves on a
//! blocked cell is replaced by the nearest passable one within `STROLL_NUDGE` cells, 0x0077E300).
//! Corpus test: skips without the install or the corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use sf_game::ai::GoalDetail;
use sf_game::{Cell, GridPlanner, MapGrid, World};
use sf_scriptapi::ScriptApi;

/// The stroll's nudge radius (`activities.rs` `STROLL_NUDGE`, 0x0077E300).
const STROLL_NUDGE: u16 = 10;
/// Where the avatar stands: a city street inside the wall ring.
const AVATAR_AT: Cell = Cell::new(420, 230);
const TICKS: u32 = 3000;

fn world_of(install: &Path, map: &Path) -> Option<(World, u32)> {
    let doc = sf_map::MapDocument::load(map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let mut world = World::new(grid, common::job_table(install));
    let platform = sf_game::CampaignTables::from_database(&db)
        .platform_of_map(&map.to_string_lossy())
        .unwrap_or(0);
    world.platform = platform;
    world.place_campaign_objects(&doc);
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.init_rts(
        &doc,
        Some(Arc::new(sf_game::rts::RtsCatalog::from_database(&db))),
        None,
    );
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    world.set_battle_rules(sf_game::BattleRules::from_database(&db));
    world.enable_creature_ai();
    Some((world, platform))
}

#[test]
fn greyfells_guards_keep_strolling_inside_their_nomadic_range() {
    let (Some(install), Some(map)) = (
        common::install_root(),
        common::corpus_map("map/campaign/000_Greyfell.map"),
    ) else {
        eprintln!("skipped: install or corpus absent");
        return;
    };
    let (mut world, platform) = world_of(&install, &map).unwrap();
    let mut api = ScriptApi::new(&install, platform).unwrap();
    api.load(&[]);
    let slot = world.free_slot().unwrap();
    let mut avatar = sf_game::Figure {
        owner: 1,
        cell: AVATAR_AT,
        ..sf_game::Figure::default()
    };
    avatar.job.task = sf_game::figure::KIND_AVATAR;
    world.insert(slot, avatar);

    let mut moves: BTreeMap<u16, u32> = BTreeMap::new();
    let mut last: BTreeMap<u16, Cell> = BTreeMap::new();
    let mut seen: Vec<(u16, Cell)> = Vec::new();
    for _ in 0..TICKS {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
        for (i, f) in world.figures() {
            if f.is_free() || f.clan != 24 {
                continue;
            }
            if last.insert(i, f.cell).is_some_and(|c| c != f.cell) {
                *moves.entry(i).or_insert(0) += 1;
            }
            seen.push((i, f.cell));
        }
    }

    let clan = world.ai.clans.get(&24).expect("clan 24 has a strategy");
    let GoalDetail::Nomadic { range } = clan.goal.detail else {
        panic!("clan 24 is not Nomadic: {:?}", clan.goal.kind);
    };
    // Ai.lua's table, as the goal read it.
    assert_eq!(
        (range.min, range.max),
        (Cell::new(390, 160), Cell::new(460, 318))
    );
    assert!(
        last.len() >= 30,
        "the six spawn points' guards stand: {}",
        last.len()
    );

    // Every guard in a stroll group walks (the goal drives them through the stroll). The one
    // member the decision leaves in the pool (it forms a group only while the pool holds more
    // than one, 0x0076F0E0) has no activity and stands.
    let strolling: Vec<u16> = clan
        .goal
        .groups
        .iter()
        .filter(|(id, _)| **id != clan.goal.pool)
        .flat_map(|(_, g)| g.members.iter().copied())
        .collect();
    assert!(
        strolling.len() + 1 >= last.len(),
        "at most one guard waits in the pool: {} of {}",
        strolling.len(),
        last.len()
    );
    for i in &strolling {
        assert!(
            moves.get(i).copied().unwrap_or(0) > 50,
            "guard {i} hardly moved: {:?}",
            moves.get(i)
        );
    }
    // And none leaves the range by more than the stroll's nudge.
    let (lo, hi) = (
        (
            range.min.x.saturating_sub(STROLL_NUDGE),
            range.min.y.saturating_sub(STROLL_NUDGE),
        ),
        (range.max.x + STROLL_NUDGE, range.max.y + STROLL_NUDGE),
    );
    let strays: Vec<_> = seen
        .iter()
        .filter(|(_, c)| c.x < lo.0 || c.y < lo.1 || c.x > hi.0 || c.y > hi.1)
        .take(5)
        .collect();
    assert!(
        strays.is_empty(),
        "guards outside {lo:?}..{hi:?}: {strays:?}"
    );
}
