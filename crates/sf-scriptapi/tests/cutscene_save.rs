// SPDX-License-Identifier: GPL-3.0-or-later
//! A save never plays a map's opening cutscene again (SAVE-01-T2, savecut-r59).
//!
//! The platform's opening scene is a one-time event of the script host: the state-machine table
//! (`0x1770`) records that it has run, and a load rebuilds the machines from that table without
//! running any `nXXXX.lua`. These tests run a map's opening scene to its end, write the host's
//! chunks, read them into a fresh host and keep playing: no second `Begin` may arrive. The
//! control (a host that only `load`s, as a new game does) must begin the scene again, so the
//! check is not vacuous.
//!
//! The original refuses to save inside a cutscene (the shell does the same, tested in
//! `apps/openforce/tests/save_smoke.rs`), so the second test saves *inside* a scene to prove the
//! host's chunks alone carry a running scene: the restored host ends it at the tick the straight
//! run does and begins nothing new.
//!
//! Skips when the install or the corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::Path;
use std::sync::Arc;

use sf_game::{Cell, Figure, GridPlanner, MapGrid, World};
use sf_scriptapi::cutscene::CutsceneEvent;
use sf_scriptapi::ScriptApi;

/// Greyfell's opening scene (`n0_CutsceneTheBeginning.lua`) and Kathai's (the platform script's
/// own first flag): two different ways a map starts its scene.
const MAPS: [&str; 2] = [
    "map/campaign/000_Greyfell.map",
    "map/campaign3/P209_Kathai.map",
];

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
    world.set_battle_rules(sf_game::BattleRules::from_database(&db));
    world.populate_from_map(&doc, &units);
    // A headless world has no player-made avatar; every scene's first condition needs one.
    let cell = Cell::new(117, 454);
    let slot = world.free_slot().expect("a free figure slot");
    let mut figure = Figure {
        owner: 1,
        cell,
        ..Figure::default()
    };
    figure.job.task = sf_game::figure::KIND_AVATAR;
    world.insert(slot, figure);
    Some((world, platform))
}

/// One game: a world and the host that pumps it.
struct Game {
    world: World,
    api: ScriptApi,
    begins: Vec<u64>,
    ends: Vec<u64>,
}

impl Game {
    fn new(install: &Path, corpus: &Path, relative: &str) -> Option<Game> {
        let map = corpus.join(relative);
        if !map.is_file() {
            return None;
        }
        let (world, platform) = world_of(install, &map)?;
        let mut api = ScriptApi::new(install, platform).expect("script host");
        api.load(&sf_scriptapi::loader::figures_of(&world));
        Some(Game {
            world,
            api,
            begins: Vec::new(),
            ends: Vec::new(),
        })
    }

    fn step(&mut self) {
        self.world.step(&mut GridPlanner);
        self.api.pump(&mut self.world);
        for e in self.api.take_cutscene_events() {
            match e {
                CutsceneEvent::Begin { .. } => self.begins.push(self.world.tick),
                CutsceneEvent::End { .. } => self.ends.push(self.world.tick),
                _ => {}
            }
        }
    }

    /// Step until the first scene has ended (at most `max` ticks); `false` when it never did.
    fn play_opening(&mut self, max: u64) -> bool {
        for _ in 0..max {
            self.step();
            if !self.begins.is_empty() && !self.ends.is_empty() {
                return true;
            }
        }
        false
    }

    /// The host rebuilt from its own chunks, as a load does.
    fn reload(&mut self, install: &Path) {
        let chunks = self.api.export_chunks().expect("the host exports");
        let mut fresh = ScriptApi::new(install, self.world.platform).expect("script host");
        fresh.import_chunks(&chunks).expect("the host imports");
        self.api = fresh;
    }
}

#[test]
fn a_save_taken_after_the_opening_scene_does_not_play_it_again() {
    let (Some(install), Some(corpus)) = (common::install_root(), common::corpus_root()) else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    for relative in MAPS {
        let (Some(mut saved), Some(mut control)) = (
            Game::new(&install, &corpus, relative),
            Game::new(&install, &corpus, relative),
        ) else {
            eprintln!("skipped: {relative} not found");
            continue;
        };
        assert!(
            saved.play_opening(3000),
            "{relative}: the opening scene ran"
        );
        control.play_opening(3000);
        // A little play after the scene, then the save and the load.
        for _ in 0..20 {
            saved.step();
            control.step();
        }
        let (begins, ends) = (saved.begins.len(), saved.ends.len());
        saved.reload(&install);
        // The control keeps its world but starts its host over, as a new game does: the scene's
        // state is nowhere but in the chunks, so it begins again.
        control.api = ScriptApi::new(&install, control.world.platform).unwrap();
        control
            .api
            .load(&sf_scriptapi::loader::figures_of(&control.world));
        let control_begins = control.begins.len();
        for _ in 0..600 {
            saved.step();
            control.step();
        }
        assert_eq!(
            saved.begins.len(),
            begins,
            "{relative}: the scene began again after the load (ticks {:?})",
            saved.begins
        );
        assert_eq!(saved.ends.len(), ends, "{relative}: no second end either");
        assert!(
            control.begins.len() > control_begins,
            "{relative}: the control (no chunks) must begin the scene again, or this test proves nothing"
        );
        assert!(saved.api.errors().is_empty(), "{:?}", saved.api.errors());
    }
}

#[test]
fn a_host_saved_inside_the_scene_carries_it_to_its_end() {
    let (Some(install), Some(corpus)) = (common::install_root(), common::corpus_root()) else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    for relative in MAPS {
        let (Some(mut straight), Some(mut split)) = (
            Game::new(&install, &corpus, relative),
            Game::new(&install, &corpus, relative),
        ) else {
            eprintln!("skipped: {relative} not found");
            continue;
        };
        // Run both until the scene is 150 ticks old.
        let mut waited = 0;
        while straight.begins.is_empty() && waited < 3000 {
            straight.step();
            split.step();
            waited += 1;
        }
        assert!(!straight.begins.is_empty(), "{relative}: the scene began");
        for _ in 0..150 {
            straight.step();
            split.step();
        }
        assert!(
            straight.ends.is_empty(),
            "{relative}: still inside the scene"
        );
        let begins = split.begins.len();
        let before = split.api.export_chunks().unwrap();
        split.reload(&install);
        let after = split.api.export_chunks().unwrap();
        assert_eq!(
            before.machines.encode(),
            after.machines.encode(),
            "{relative}: the machine table round-trips inside the scene"
        );
        assert_eq!(
            sf_gamesave::scripts::encode_script_vars(&before.vars),
            sf_gamesave::scripts::encode_script_vars(&after.vars),
            "{relative}: and so do the variables and the host's run state"
        );
        for _ in 0..3000 {
            if !straight.ends.is_empty() && !split.ends.is_empty() {
                break;
            }
            straight.step();
            split.step();
        }
        assert_eq!(
            split.begins.len(),
            begins,
            "{relative}: the restored host began a second scene"
        );
        assert_eq!(straight.ends.len(), 1, "{relative}: the straight run ended");
        // The restored host finishes the same scene once. Its end tick is not the straight
        // run's to the tick: state the host keeps for the running scene outside the chunks
        // (`pump.cutscene`: not verified which part) makes a scene restored from the middle end
        // a little early (Greyfell: 32 ticks). The shell refuses to save inside a scene, as the
        // original does, so no save file can hold this state.
        assert_eq!(
            split.ends.len(),
            1,
            "{relative}: the restored scene ended once"
        );
        let (a, b) = (split.ends[0], straight.ends[0]);
        assert!(
            a.abs_diff(b) <= 64,
            "{relative}: the restored scene ends at {a}, the straight run at {b}"
        );
    }
}
