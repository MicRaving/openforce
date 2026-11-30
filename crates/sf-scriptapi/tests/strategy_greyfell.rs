// SPDX-License-Identifier: GPL-3.0-or-later
//! Greyfell headless with the strategy AI on (AI-01): the run starts from the T-001 start with
//! the script host (which reads `script/p63/Ai.lua`), the battle rules and the map's monuments.
//!
//! 1. The animals and camps roam; the Agressive goblin camp (clan 27) mills about its home point.
//! 2. The hero shows itself at the edge of the camp's sight: the goblins that see it are alarmed
//!    and the alarm runs through the camp (AI-01-16).
//! 3. The hero claims the monument at (194, 293): on the next pass the alarmed camp sends an
//!    attack wave of its crew above `MinimalHomePointCrew` at the player (AI-01-10).
//!
//! Skips when the install, the corpus map or the trace is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::ai::{ai_flags, GoalKind};
use sf_game::figure::figure_flags;
use sf_game::{Cell, ClaimedMonument, GridPlanner, World};
use sf_scriptapi::ScriptApi;

const CAMP: u8 = 27;
const HOME: Cell = Cell::new(192, 166);
const MONUMENT: Cell = Cell::new(194, 293);

fn alive_members(world: &World, clan: u8) -> Vec<u16> {
    world
        .figures()
        .filter(|(_, f)| {
            !f.is_free() && f.clan == clan && f.owner == 0 && !f.has_flag(figure_flags::DEAD)
        })
        .map(|(i, _)| i)
        .collect()
}

fn chebyshev(a: Cell, b: Cell) -> u16 {
    a.x.abs_diff(b.x).max(a.y.abs_diff(b.y))
}

fn run() -> Option<String> {
    let install = common::install_root()?;
    let ticks = common::read_ticks("T-001", 2)?;
    let grid = common::greyfell_grid(&install)?;
    let doc =
        sf_map::MapDocument::load(&common::corpus_map("map/campaign/000_Greyfell.map")?).ok()?;
    let tables = common::tables(&ticks);
    let mut world = World::new(grid, common::job_table(&install));
    world.units = Some(common::unit_catalog(&install)?);
    world.set_battle_rules(common::battle_rules(&install)?);
    world.rts = sf_game::rts::RtsState::from_map(&doc, None, None, 60);
    world.enable_creature_ai();
    for (slot, f) in &tables[0] {
        world.insert(*slot, f.clone());
    }
    world.tick = 1;
    let mut api = ScriptApi::new(&install, 63).expect("script host");
    api.pump(&mut world);
    world.step(&mut GridPlanner);
    let mut avatar = 0;
    for (slot, f) in &ticks[1].changed {
        if !tables[0].contains_key(slot) {
            world.insert(*slot, f.clone());
            if f.owner == 1 && f.unit_id == 0 {
                avatar = *slot;
            }
        }
    }
    api.pump(&mut world);
    let mut out = String::new();
    let step = |world: &mut World, api: &mut ScriptApi| {
        world.step(&mut GridPlanner);
        api.pump(world);
        api.take_cutscene_events();
        api.take_dialog();
    };

    // 1. Roaming.
    let mut roamed = std::collections::BTreeSet::new();
    let mut farthest = 0u16;
    while world.tick < 600 {
        step(&mut world, &mut api);
        if World::is_ai_tick_for(world.tick, world.rules.ai_period) {
            for (i, f) in world.figures() {
                if f.owner == 0 && f.activity != 0 && f.job.id.0 == 38 {
                    roamed.insert(i);
                }
            }
        }
        for m in alive_members(&world, CAMP) {
            farthest = farthest.max(chebyshev(world.figure(m).unwrap().cell, HOME));
        }
    }
    let camp = &world.ai.clans[&CAMP];
    assert_eq!(camp.goal.kind, GoalKind::Agressive);
    assert_eq!(camp.home.cell, HOME);
    assert!(roamed.len() > 50, "figures roamed: {}", roamed.len());
    assert!(farthest <= 12, "the camp stays home: {farthest}");
    out.push_str(&format!(
        "roaming by tick 600: {} figures walked, camp at most {farthest} from home\n",
        roamed.len()
    ));
    for (id, c) in &world.ai.clans {
        out.push_str(&format!(
            "  clan {id:>2}: {:?}, {} members, {} groups\n",
            c.goal.kind,
            c.members.len(),
            c.goal.groups.len()
        ));
    }

    // 2. The hero at the edge of the camp's sight, out of its reach.
    let crew = alive_members(&world, CAMP);
    let race = world.figure(crew[0]).unwrap().race;
    let vis = world
        .battle
        .as_ref()
        .unwrap()
        .vis_range(race, world.daylight());
    let watch = Cell::new(HOME.x - u16::from(vis).saturating_sub(2), HOME.y);
    sf_scriptapi::figures::teleport(&mut world, avatar, watch);
    let end = world.tick + 48;
    while world.tick < end {
        step(&mut world, &mut api);
    }
    let alarmed: Vec<u16> = alive_members(&world, CAMP)
        .into_iter()
        .filter(|&m| world.figure(m).unwrap().ai_flags & ai_flags::ALARMED != 0)
        .collect();
    out.push_str(&format!(
        "hero at {watch:?} (vision {vis}): {} of {} goblins alarmed\n",
        alarmed.len(),
        crew.len()
    ));
    assert!(!alarmed.is_empty(), "the camp noticed the hero");
    let groups_before = world.ai.clans[&CAMP].goal.groups.len();
    assert_eq!(
        groups_before, 1,
        "not ready: the player owns no monument yet"
    );

    // 3. The claim, far from the camp.
    sf_scriptapi::figures::teleport(&mut world, avatar, Cell::new(MONUMENT.x, MONUMENT.y - 3));
    let id = world
        .rts
        .monuments
        .iter()
        .filter(|(_, m)| m.kind != 0x301)
        .min_by_key(|(_, m)| chebyshev(m.cell, MONUMENT))
        .map(|(i, _)| *i)
        .unwrap();
    world.rts.monuments.get_mut(&id).unwrap().owner = 1;
    world.claimed_monuments.push(ClaimedMonument {
        cell: MONUMENT,
        player: 1,
    });
    let claimed_at = world.tick;
    while !World::is_ai_tick_for(world.tick, world.rules.ai_period) || world.tick == claimed_at {
        step(&mut world, &mut api);
    }
    let camp = &world.ai.clans[&CAMP];
    let wave: Vec<u16> = camp
        .goal
        .groups
        .values()
        .filter(|g| g.kind == 8)
        .flat_map(|g| g.members.iter().copied())
        .collect();
    let pool = camp.goal.groups[&camp.goal.pool].members.len();
    out.push_str(&format!(
        "tick {}: attack wave of {} ({wave:?}), {pool} stay home\n",
        world.tick,
        wave.len()
    ));
    assert!(
        !wave.is_empty(),
        "the alarmed camp attacks once the player is ready"
    );
    let start: Vec<u16> = wave
        .iter()
        .map(|&m| chebyshev(world.figure(m).unwrap().cell, MONUMENT))
        .collect();
    let end = world.tick + 300;
    while world.tick < end {
        step(&mut world, &mut api);
    }
    let now: Vec<u16> = wave
        .iter()
        .filter(|&&m| !world.figure(m).unwrap().has_flag(figure_flags::DEAD))
        .map(|&m| chebyshev(world.figure(m).unwrap().cell, MONUMENT))
        .collect();
    out.push_str(&format!(
        "distance to the monument: {start:?} -> {now:?} after 300 ticks\n"
    ));
    let closer = now.iter().zip(start.iter()).filter(|(n, s)| n < s).count();
    assert!(
        closer * 2 >= now.len().max(1),
        "the wave marches on the player"
    );
    Some(out)
}

#[test]
fn greyfell_camps_roam_notice_the_hero_and_attack_after_the_claim() {
    let out = std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
    match out {
        Some(text) => println!("{text}"),
        None => println!("skip: install, map or trace absent"),
    }
}
