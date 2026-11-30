// SPDX-License-Identifier: GPL-3.0-or-later
//! pt-grey F5: the level-1 avatar's kills of Greyfell's goblins (map-placed and RTS-spawned) and
//! the experience each pays (FIG-STAT: 0x00625CA0, the falloff per unit type). The goblins are
//! struck down by the avatar's blows (`deal_damage` with the avatar as the source builds the hate
//! the credit reads); the total is compared with the rule's own table.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use sf_game::experience::{kill_xp, XpCatalog};
use sf_game::figure::figure_flags;
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::RtsCatalog;
use sf_game::{ClaimedMonument, GridPlanner, World};
use sf_scriptapi::ScriptApi;

#[test]
fn the_avatar_s_goblin_kills_pay_what_the_falloff_rule_says() {
    let Some(install) = common::install_root() else {
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/000_Greyfell.map") else {
        return;
    };
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let grid = common::greyfell_grid(&install).unwrap();
    let units = common::unit_catalog(&install).unwrap();
    let mut world = World::new(grid, common::job_table(&install));
    world.set_battle_rules(common::battle_rules(&install).unwrap());
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.populate_from_map(&doc, &units);
    world.init_rts(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(Arc::new(FootprintCatalog::from_database(&db))),
    );
    let xp_catalog = Arc::new(XpCatalog::from_database(&db));
    world.xp.catalog = Some(xp_catalog.clone());
    let at = sf_game::campaign_start_cell(&doc, world.grid.size()).unwrap();
    let mut hero = units.build_avatar(
        &sf_game::AvatarChoice::default(),
        &sf_game::StarterKit::default(),
        at,
    );
    hero.cell = at;
    hero.destination = at;
    let avatar = world.free_slot().unwrap();
    world.insert(avatar, hero);
    world.start_idle(avatar);
    world.units = Some(units);
    let mut api = ScriptApi::new(&install, 63).unwrap();
    let owner = world.figure(avatar).unwrap().owner;

    let mut step = |world: &mut World, ticks: u64| {
        let end = world.tick + ticks;
        while world.tick < end {
            if let Some(f) = world.figure_mut(avatar) {
                f.stats.life.used = 0;
                f.flags &= !figure_flags::DEAD;
            }
            world.step(&mut GridPlanner);
            api.pump(world);
            api.take_cutscene_events();
            api.take_dialog();
        }
    };
    step(&mut world, 1500);
    world.claimed_monuments.push(ClaimedMonument {
        cell: sf_game::Cell::new(194, 293),
        player: 1,
    });
    step(&mut world, 4000);

    let mut counts: BTreeMap<u16, u32> = BTreeMap::new();
    let mut expected = 0u32;
    let mut lines = Vec::new();
    for round in 0..4 {
        let goblins: Vec<(u16, u16, u16)> = world
            .figures()
            .filter(|(_, f)| {
                !f.is_free() && f.clan == 27 && f.owner == 0 && !f.has_flag(figure_flags::DEAD)
            })
            .map(|(i, f)| (i, f.unit_id, f.owner))
            .collect();
        for (slot, unit, _) in goblins.iter().take(8) {
            let before = world.xp.hero(owner).map_or(0, |h| h.xp);
            world.deal_damage(avatar, *slot, 30_000);
            step(&mut world, 3);
            let after = world.xp.hero(owner).map_or(0, |h| h.xp);
            let n = counts.entry(*unit).or_default();
            *n += 1;
            let row = xp_catalog.unit(*unit);
            let rule = row.map_or(0, |r| kill_xp(r.gain, r.falloff, 1, *n));
            expected += rule;
            assert_eq!(after - before, rule, "slot {slot} unit {unit} kill #{n}");
            lines.push(format!(
                "round {round} slot {slot} unit {unit}: kill #{n} of the type, base/falloff {:?}, rule {rule}, paid {}",
                row.map(|r| (r.gain, r.falloff)),
                after - before
            ));
        }
        step(&mut world, 1500);
    }
    for l in &lines {
        println!("{l}");
    }
    let total = world.xp.hero(owner).map_or(0, |h| h.xp);
    println!("avatar xp {total}, the rule's sum {expected}");
    assert_eq!(total, expected, "a level-1 start has no experience yet");
    assert!(
        expected > 0 && lines.len() >= 8,
        "enough goblins were killed"
    );
}
