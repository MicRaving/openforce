// SPDX-License-Identifier: GPL-3.0-or-later
//! Round-47 finding 5 on the second campaign: P206 Red Wastes' ghost Urias and its
//! `Umspawn{UnitId = self, Target = Avatar}` (`script/P206/n8784.lua`). The platform-load event
//! sets `BitteUmspawnen` and the script's `AvoidUmspawnAfterMapStartCutscene` transition spends it
//! (the scene must not move the ghost); the umspawn then waits on
//! `ODER(AvatarLocalTeleport{}, IsNpcFlagTrue{BitteUmspawnen})`. The event condition is nested in
//! the OR, so the pump's event latch must reach into logical conditions (P206 was broken: a
//! teleport left Urias standing at his post). When it fires, the vanish+spawn carries no unit
//! (`UnitId = self` is 0) and the engine's constructor resolves the npc table (0x008D3E00).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::{Cell, GridPlanner, MapGrid, World};
use sf_scriptapi::ScriptApi;

const URIAS: u32 = 8784;
const URIAS_UNIT: u16 = 931;

struct Run {
    world: World,
    api: ScriptApi,
    avatar: u16,
}

impl Run {
    fn start() -> Option<Run> {
        let install = common::install_root()?;
        let map = common::corpus_map("map/Campaign3/P206_Red_Wastes.map")?;
        let doc = sf_map::MapDocument::load(&map).ok()?;
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
        let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
        let grid = MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
        let mut world = World::new(grid, common::job_table(&install));
        let platform = sf_game::CampaignTables::from_database(&db)
            .platform_of_map(&map.to_string_lossy())
            .unwrap_or(0);
        world.platform = platform;
        world.place_campaign_objects(&doc);
        world.buildings = sf_game::buildings::Buildings::from_map(&doc);
        let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
        world.units = Some(units.clone());
        world.populate_from_map(&doc, &units);
        let at = sf_game::campaign_start_cell(&doc, world.grid.size())?;
        let mut hero = units.build_avatar(
            &sf_game::AvatarChoice::default(),
            &sf_game::StarterKit::default(),
            at,
        );
        hero.cell = at;
        hero.destination = at;
        let avatar = world.free_slot()?;
        world.insert(avatar, hero);
        world.start_idle(avatar);
        let mut api = ScriptApi::new(&install, platform).expect("script host");
        api.load(&sf_scriptapi::loader::figures_of(&world));
        Some(Run { world, api, avatar })
    }

    fn run_for(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.world.step(&mut GridPlanner);
            self.api.pump(&mut self.world);
        }
    }

    fn urias(&self) -> Option<(Cell, u16, u16)> {
        self.world
            .find_npc(URIAS)
            .and_then(|i| self.world.figure(i))
            .map(|f| (f.cell, f.unit_id, f.owner))
    }
}

#[test]
fn the_ghost_follows_the_avatars_local_teleport() {
    let Some(mut run) = Run::start() else {
        eprintln!("skipped: install or corpus absent");
        return;
    };
    // The opening: the platform-load flag is spent by the avoid-scene state, so the ghost stands
    // at its post.
    run.run_for(700);
    let before = run.urias().expect("Urias stands on the map");
    assert_eq!(before.1, URIAS_UNIT, "his own unit");
    assert_eq!(before.2, 0, "still the npc side");
    assert!(
        sf_game::handlers::chebyshev(before.0, Cell::new(295, 471)) < 30,
        "near his post, not vanished: {:?}",
        before.0
    );

    // The shell raises event 0x33 when the avatar jumps cells (a bindstone jump, `hero_at`).
    let fired_before = run.api.fired().len();
    run.api.avatar_teleported();
    run.run_for(200);
    let after = run.urias().expect("Urias comes back");
    let avatar_cell = run.world.figure(run.avatar).unwrap().cell;
    assert!(
        sf_game::handlers::chebyshev(after.0, avatar_cell) <= 3,
        "the umspawn puts him at the avatar: ghost {:?}, avatar {avatar_cell:?}",
        after.0
    );
    assert_eq!(after.1, URIAS_UNIT);
    assert!(
        run.api
            .fired()
            .iter()
            .skip(fired_before)
            .any(|f| f.npc == URIAS && f.transition.contains("Umspawn")),
        "the umspawn transition fired"
    );
    assert!(run.api.errors().is_empty(), "{:?}", run.api.errors());
}
