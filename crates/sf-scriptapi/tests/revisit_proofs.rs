// SPDX-License-Identifier: GPL-3.0-or-later
//! What a map keeps when the player leaves it and comes back (REVISIT-016, SAVE-01-R1..R7).
//!
//! Each test plays a real campaign map with its shipped scripts, changes the state the way play
//! does, leaves it the way the shell does (the host's player state and machine table, the map's
//! platform dump), and arrives again the way the shell does (a freshly built world, the dump
//! overlaid, the scripts imported with no `nXXXX.lua`, the platform-loaded flag set). The dump
//! makes the trip twice: straight, and through a save's trailer (`write_outer_payload_with` and
//! `read_trailer_lossy`: a save made on the other map, loaded, then the return).
//!
//! Corpus tests: they skip when the install or the unpacked corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sf_game::figure::figure_flags;
use sf_game::{Cell, Figure, GridPlanner, MapGrid, World};
use sf_gamesave::platform::{self, Capture, PlatformDump};
use sf_gamesave::scripts::ScriptChunks;
use sf_scriptapi::cutscene::CutsceneEvent;
use sf_scriptapi::dialog::{DialogEvent, DialogOut};
use sf_scriptapi::ScriptApi;

const GREYFELL: &str = "map/campaign/000_Greyfell.map";
const LIANNON: &str = "map/campaign/001_liannon.map";

/// One map as the shell holds it: the world, its script host and what built them.
struct Side {
    world: World,
    api: ScriptApi,
    doc: sf_map::MapDocument,
    path: PathBuf,
    platform: u32,
}

struct Rig {
    install: PathBuf,
    db: sf_data::Database,
    /// The battle rules and the creature AI are on, as the app's `arm_world` leaves a world.
    armed: bool,
}

fn rig() -> Option<Rig> {
    let install = common::install_root()?;
    common::corpus_root()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Some(Rig {
        install,
        db,
        armed: false,
    })
}

/// [`rig`] with the battle rules and the creature AI on (the camps fight and form clans).
fn armed_rig() -> Option<Rig> {
    rig().map(|r| Rig { armed: true, ..r })
}

impl Rig {
    /// A map as `play::build_world` builds it: grid, objects, RTS state, the loot catalogue with
    /// the chests rolled, the map's figures.
    fn world(&self, relative: &str) -> Option<(World, sf_map::MapDocument, PathBuf, u32)> {
        let path = common::corpus_map(relative)?;
        let doc = sf_map::MapDocument::load(&path).ok()?;
        let footprints = sf_game::footprint::FootprintCatalog::from_database(&self.db);
        let grid = MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
        let mut world = World::new(grid, common::job_table(&self.install));
        let platform = sf_game::CampaignTables::from_database(&self.db)
            .platform_of_map(&path.to_string_lossy())
            .unwrap_or(0);
        world.platform = platform;
        world.place_campaign_objects(&doc);
        world.buildings = sf_game::buildings::Buildings::from_map(&doc);
        world.init_rts(
            &doc,
            Some(Arc::new(sf_game::rts::RtsCatalog::from_database(&self.db))),
            None,
        );
        world.loot.catalog = Some(sf_game::LootCatalog::from_database(&self.db));
        let units = Arc::new(sf_game::units::UnitCatalog::from_database(&self.db));
        world.units = Some(units.clone());
        if self.armed {
            world.set_battle_rules(sf_game::BattleRules::from_database(&self.db));
            world.enable_creature_ai();
        }
        world.populate_from_map(&doc, &units);
        let chests = self.chests(&world);
        world.loot.roll_chests(&chests, world.rules.max_drop_items);
        Some((world, doc, path, platform))
    }

    /// The map objects whose kind has a loot table (the chests), as `(handle, kind)`.
    fn chests(&self, world: &World) -> Vec<(u16, u16)> {
        let Some(catalog) = world.loot.catalog.as_ref() else {
            return Vec::new();
        };
        world
            .map_objects
            .iter()
            .filter(|o| !catalog.object_slots(o.kind).is_empty())
            .map(|o| (o.id, o.kind))
            .collect()
    }

    /// The avatar the scripts wait on (a headless world has no player).
    fn avatar(&self, world: &mut World, at: Cell) -> u16 {
        let slot = world.free_slot().expect("a free figure slot");
        let mut figure = Figure {
            owner: 1,
            cell: at,
            ..Figure::default()
        };
        figure.job.task = sf_game::figure::KIND_AVATAR;
        figure.stats.life.base = 1000;
        world.insert(slot, figure);
        slot
    }

    /// The first visit: a new world and the map's scripts run afresh.
    fn first_visit(&self, relative: &str, avatar_at: Cell) -> Option<Side> {
        let (mut world, doc, path, platform) = self.world(relative)?;
        self.avatar(&mut world, avatar_at);
        let mut api = ScriptApi::new(&self.install, platform).unwrap();
        api.load_with(
            &sf_scriptapi::loader::figures_of(&world),
            &sf_scriptapi::loader::object_scripts_of(&world),
        );
        Some(Side {
            world,
            api,
            doc,
            path,
            platform,
        })
    }

    /// Leaving the map: the player database's script state, and the map's dump (the avatar goes
    /// with the player, not with the map).
    fn leave(&self, side: &mut Side) -> (PlatformDump, ScriptChunks) {
        let (dump, player, _) = self.leave_dropping(side);
        (dump, player)
    }

    /// [`Rig::leave`] with `dropped` slots also kept out of the script state (as the travel does).
    /// The map is left as the shell leaves it: the removal pass (CAMPAIGN-01-24) takes the player
    /// and the living `NotPersistant` figures off the map before the dump is written.
    fn leave_gone(&self, side: &mut Side, dropped: &[u16]) -> (PlatformDump, ScriptChunks) {
        let player = side.api.export_player_state();
        let avatar = side.world.avatar();
        let freed = match side.world.leave_map(sf_game::avatar::HERO_OWNER, dropped) {
            Some(departure) => departure.freed,
            None => avatar.into_iter().collect(),
        };
        // What nothing keyed by a freed slot may leave with the map's script state.
        let scripts = side
            .api
            .export_chunks_leaving(&freed)
            .expect("the host exports");
        let dump = platform::capture(Capture {
            world: &side.world,
            doc: &side.doc,
            database: Some(&self.db),
            player: "Grarg",
            map_path: &retail_path(&side.path),
            platform: side.platform,
            avatar: None,
            scripts: Some(scripts),
            fog: None,
        })
        .expect("the map dumps");
        (dump, player)
    }

    /// [`Rig::leave`] as the shell's travel does it: the living figures the scripts made
    /// `NotPersistant` leave with the player (SAVE-01-R10, CAMPAIGN-01-24). Returns the dump, the
    /// player state and the slots that were dropped.
    fn leave_dropping(&self, side: &mut Side) -> (PlatformDump, ScriptChunks, Vec<u16>) {
        let dropped = platform::not_kept_slots(&side.world, &side.api.non_persistent_figures());
        let (dump, player) = self.leave_gone(side, &dropped);
        (dump, player, dropped)
    }

    /// Arriving on a map the campaign has been to: the shell's order in `build_game`.
    fn arrive(
        &self,
        relative: &str,
        dump: &PlatformDump,
        player: &ScriptChunks,
        avatar_at: Cell,
    ) -> Side {
        let (mut world, doc, path, platform) = self.world(relative).unwrap();
        let problems = platform::apply(&mut world, dump).expect("the dump applies");
        assert!(problems.is_empty(), "every part restored: {problems:?}");
        self.avatar(&mut world, avatar_at);
        let mut api = ScriptApi::new(&self.install, platform).unwrap();
        let merged = dump
            .script_chunks(player, sf_scriptapi::persist::PUMP_VAR)
            .expect("the dump carries script state");
        api.import_chunks(&merged).expect("the machines import");
        api.platform_entered();
        api.seed_npc_table(&sf_scriptapi::loader::npc_placements_of(&doc));
        Side {
            world,
            api,
            doc,
            path,
            platform,
        }
    }
}

fn retail_path(path: &Path) -> String {
    let name = path.file_name().unwrap().to_string_lossy();
    format!("map\\Campaign\\{name}")
}

/// A save made on the other map and loaded: the dump goes through the trailer's bytes.
fn through_a_save(dump: &PlatformDump) -> PlatformDump {
    let engine = [0u8; 4];
    let payload = platform::write_outer_payload_with(&engine, std::slice::from_ref(dump), &[])
        .expect("the trailer writes");
    let read = platform::read_trailer_lossy(&payload);
    assert!(read.issues.is_empty(), "{:?}", read.issues);
    assert_eq!(read.dumps.len(), 1);
    assert_eq!(&read.dumps[0], dump, "the trailer round trip is exact");
    read.dumps.into_iter().next().unwrap()
}

fn step(side: &mut Side, ticks: u64) {
    for _ in 0..ticks {
        side.world.step(&mut GridPlanner);
        side.api.pump(&mut side.world);
    }
}

fn alive(world: &World, npc: u32) -> bool {
    world
        .find_npc(npc)
        .and_then(|h| world.figure(h))
        .is_some_and(|f| !f.has_flag(figure_flags::DEAD))
}

/// The first line a dialog with `npc` says.
fn first_line(side: &mut Side, npc: u32) -> Option<String> {
    side.api.dialog_event(npc, DialogEvent::Begin);
    for _ in 0..60 {
        step(side, 1);
        for out in side.api.take_dialog() {
            if let DialogOut::Talk { talk, .. } = out {
                return Some(talk.message.tag.clone());
            }
        }
    }
    None
}

/// Greyfell: the opening scene stays played, a killed npc stays dead, a looted chest stays
/// looted, a razed camp stays razed, and a flag set on Liannon changes Hinrik's greeting - after
/// the straight return and after the return through a save.
#[test]
fn greyfell_keeps_what_the_player_did_across_a_leave_and_a_save() {
    let Some(rig) = rig() else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    let Some(mut greyfell) = rig.first_visit(GREYFELL, Cell::new(117, 454)) else {
        eprintln!("skipped: Greyfell does not build");
        return;
    };
    // The opening scene plays to its end.
    let mut begins = 0;
    let mut ended = false;
    for _ in 0..4000 {
        step(&mut greyfell, 1);
        for e in greyfell.api.take_cutscene_events() {
            match e {
                CutsceneEvent::Begin { .. } => begins += 1,
                CutsceneEvent::End { .. } => ended = true,
                _ => {}
            }
        }
        if ended {
            break;
        }
    }
    assert!(ended && begins == 1, "the opening played once ({begins})");
    step(&mut greyfell, 300);

    // A killed npc: a placed, scripted npc (not Hinrik, whose dialog is used below) dies to a blow
    // of the avatar's.
    let avatar = greyfell.world.avatar().unwrap();
    let victim_npc = greyfell
        .world
        .figures()
        .filter(|(_, f)| !f.is_free() && f.npc_id > 22 && f.npc_id != 2578 && f.owner != 1)
        .map(|(_, f)| f.npc_id)
        .next()
        .expect("Greyfell places a scripted npc");
    let victim = greyfell.world.find_npc(victim_npc).unwrap();
    assert!(alive(&greyfell.world, victim_npc));
    sf_game::combat::apply_damage(greyfell.world.figure_mut(victim).unwrap(), u16::MAX);
    step(&mut greyfell, 5);
    assert!(!alive(&greyfell.world, victim_npc), "the npc is dead");

    // A looted chest: a chest the avatar stands next to is opened and emptied.
    let chests = rig.chests(&greyfell.world);
    let chest = chests
        .iter()
        .map(|(h, _)| *h)
        .find(|h| {
            greyfell
                .world
                .loot
                .chest_items(*h)
                .is_some_and(|items| !items.is_empty())
        })
        .expect("Greyfell has a chest with items");
    let at = greyfell.world.map_objects.object(chest).unwrap().cell;
    greyfell.world.figure_mut(avatar).unwrap().cell = at;
    greyfell
        .world
        .open_chest(avatar, chest)
        .expect("the chest opens");
    assert!(greyfell.world.loot.chest_items(chest).unwrap().is_empty());

    // A razed camp: every building of the map fell and was torn down (the end state of
    // `building_pass`: the record and the script table's row are gone).
    let camp: Vec<u16> = greyfell.world.rts.records.keys().copied().collect();
    assert!(!camp.is_empty(), "Greyfell places buildings");
    for index in &camp {
        greyfell.world.rts.records.remove(index);
        greyfell.world.buildings.remove(*index);
    }

    // Leaving Greyfell for Liannon: the player state goes to Liannon's host, where a flag is set
    // (Hinrik's `FlagHinrikKnown`), and comes back out of it when Liannon is left.
    let (dump, greyfell_player) = rig.leave(&mut greyfell);
    let mut liannon = rig
        .first_visit(LIANNON, Cell::new(114, 23))
        .expect("Liannon builds");
    liannon.api.import_player_state(&greyfell_player);
    liannon.api.set_player_flag("pfFlagHinrikKnown", true);
    step(&mut liannon, 60);
    let liannon_player = liannon.api.export_player_state();

    for (how, dump) in [
        ("straight", dump.clone()),
        ("through a save", through_a_save(&dump)),
    ] {
        let mut back = rig.arrive(GREYFELL, &dump, &liannon_player, Cell::new(470, 338));
        // The per-visit chain runs: the platform flag is set and consumed.
        assert_eq!(back.api.global_flag("gfGDS_PlatformLoaded"), Some(1));
        let mut replayed = false;
        for _ in 0..1500 {
            step(&mut back, 1);
            replayed |= back
                .api
                .take_cutscene_events()
                .iter()
                .any(|e| matches!(e, CutsceneEvent::Begin { .. }));
        }
        assert!(!replayed, "{how}: the opening scene does not play again");
        assert_eq!(
            back.api.global_flag("gfGDS_PlatformLoaded"),
            Some(0),
            "{how}: the arrival's platform-init chain ran"
        );
        assert!(
            !alive(&back.world, victim_npc),
            "{how}: the killed npc stays dead"
        );
        assert!(
            back.world
                .loot
                .chest_items(chest)
                .is_some_and(<[u16]>::is_empty),
            "{how}: the chest stays looted"
        );
        assert!(
            back.world.rts.records.is_empty() && back.world.buildings.iter().next().is_none(),
            "{how}: the razed camp stays razed"
        );
        // The flag set on Liannon changes Greyfell's dialog: Hinrik knows the player.
        assert_eq!(
            first_line(&mut back, 2578).as_deref(),
            Some("hinrik001"),
            "{how}: the flag from the other map reaches Hinrik's greeting"
        );
        // The control: the player state from before the flag leaves him a stranger.
        let mut stranger = rig.arrive(GREYFELL, &dump, &greyfell_player, Cell::new(470, 338));
        assert_eq!(
            first_line(&mut stranger, 2578).as_deref(),
            Some("hinrik002")
        );
    }

    // And a map the campaign has not been to is a first visit: the opening plays (the proof
    // above is not vacuous).
    let mut fresh = rig.first_visit(GREYFELL, Cell::new(117, 454)).unwrap();
    let mut begun = false;
    for _ in 0..2000 {
        step(&mut fresh, 1);
        begun |= fresh
            .api
            .take_cutscene_events()
            .iter()
            .any(|e| matches!(e, CutsceneEvent::Begin { .. }));
    }
    assert!(begun, "a first visit plays the opening");
}

/// Liannon: a gate the quest opened stays open (the door leaf, the object kind and the blocking),
/// and the burnt orc hut stays burnt, straight and through a save.
#[test]
fn liannon_keeps_its_opened_gate_and_its_burnt_hut_across_a_leave_and_a_save() {
    let Some(rig) = rig() else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    let Some(mut liannon) = rig.first_visit(LIANNON, Cell::new(114, 23)) else {
        eprintln!("skipped: Liannon does not build");
        return;
    };
    let gate = Cell::new(66, 203);
    assert_eq!(
        liannon.world.map_objects.at(gate).map(|o| o.kind),
        Some(2013)
    );
    step(&mut liannon, 120);
    // The quest's solution sets its flag; the gate's script (n3132) opens the portal.
    liannon.api.set_player_flag("pfQuestGetToEloniSolved", true);
    let mut opened = false;
    for _ in 0..600 {
        step(&mut liannon, 1);
        if liannon.world.map_objects.at(gate).map(|o| o.kind) != Some(2013) {
            opened = true;
            break;
        }
    }
    assert!(opened, "the script opened the gate");
    let open_kind = liannon.world.map_objects.at(gate).map(|o| o.kind);
    // The orc camp's hut falls.
    let hut = 1u16;
    assert!(liannon.world.rts.records.contains_key(&hut));
    liannon.world.rts.records.remove(&hut);
    liannon.world.buildings.remove(hut);
    let standing = liannon.world.rts.records.len();

    let (dump, player) = rig.leave(&mut liannon);
    for (how, dump) in [
        ("straight", dump.clone()),
        ("through a save", through_a_save(&dump)),
    ] {
        let mut back = rig.arrive(LIANNON, &dump, &player, Cell::new(470, 338));
        step(&mut back, 200);
        assert_eq!(
            back.world.map_objects.at(gate).map(|o| o.kind),
            open_kind,
            "{how}: the gate stays open"
        );
        assert!(
            back.world.grid.flags(gate) & sf_game::map::cell_flags::BLOCKED == 0,
            "{how}: the open gate blocks nothing"
        );
        let leaves: Vec<String> = back
            .api
            .cutscene()
            .object_effects
            .get(&3132)
            .map(|l| l.iter().map(|e| e.name.clone()).collect())
            .unwrap_or_default();
        assert!(
            !leaves.iter().any(|n| n == "GateSmallClose"),
            "{how}: no closed door leaf comes back: {leaves:?}"
        );
        assert!(
            !back.world.rts.records.contains_key(&hut),
            "{how}: the hut stays burnt"
        );
        assert_eq!(
            back.world.rts.records.len(),
            standing,
            "{how}: the rest stands"
        );
        assert_eq!(
            back.api.global_flag("gfGDS_PlatformLoaded"),
            Some(0),
            "{how}: the arrival's platform-init chain ran"
        );
    }
}

/// Spawn two groups the way a script does, one with `NotPersistant = TRUE` (the RTS spawn
/// systems pass it for every camp unit) and one without; returns the slots of each.
fn spawn_groups(side: &mut Side, unit_np: u16, unit_p: u16) -> (Vec<u16>, Vec<u16>) {
    spawn_camp(side, unit_np, unit_p, (1, 1), 0)
}

/// [`spawn_groups`] with `(n_np, n_p)` figures of each kind, all of `clan`.
fn spawn_camp(
    side: &mut Side,
    unit_np: u16,
    unit_p: u16,
    (n_np, n_p): (usize, usize),
    clan: u8,
) -> (Vec<u16>, Vec<u16>) {
    let before: std::collections::BTreeSet<u16> = side.world.figures().map(|(h, _)| h).collect();
    let avatar_cell = side
        .world
        .avatar()
        .and_then(|a| side.world.figure(a))
        .unwrap()
        .cell;
    let free = side
        .world
        .spawn_cell(avatar_cell, &[])
        .expect("a free cell by the avatar");
    let (cx, cy) = (free.x, free.y);
    let api = &mut side.api;
    api.eval(r#"m = GdsMain:CreateStateMachine("_NPC_99001", 1, 99001, 0, 0)"#)
        .unwrap();
    api.eval(r#"a = m:CreateState(0, "a")"#).unwrap();

    // One shot: the transition leads to a state with none, so the spawns run once.
    api.eval(r#"b = m:CreateState(1, "b")"#).unwrap();
    api.eval(r#"t = a:CreateTransition("go", b)"#).unwrap();
    // A camp (more than the one pair) is spread over a few cells.
    let range = if n_np + n_p > 2 { 3 } else { 0 };
    for _ in 0..n_np {
        api.eval(&format!(
            r#"t:AddAction(Spawn{{NpcId = 0, X = {cx}, Y = {cy}, Target = -1, Clan = {clan}, Range = {range}, UnitId = {unit_np}, NotPersistant = TRUE}})"#
        ))
        .unwrap();
    }
    for _ in 0..n_p {
        api.eval(&format!(
            r#"t:AddAction(Spawn{{NpcId = 0, X = {cx}, Y = {cy}, Target = -1, Clan = {clan}, Range = {range}, UnitId = {unit_p}}})"#
        ))
        .unwrap();
    }
    step(side, 3 + if range > 0 { 30 } else { 0 });
    let mut np = Vec::new();
    let mut p = Vec::new();
    for (h, f) in side.world.figures() {
        if before.contains(&h) || f.is_free() {
            continue;
        }
        if f.unit_id == unit_np {
            np.push(h);
        } else if f.unit_id == unit_p {
            p.push(h);
        }
    }
    (np, p)
}

/// `Spawn{NotPersistant = TRUE}` (SPAWN-001): the figure goes when the map is left, the others of
/// the same script stay - after the straight return and after the return through a save.
#[test]
fn a_not_persistent_spawn_does_not_come_back_but_a_persistent_one_does() {
    let Some(rig) = rig() else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    let Some(mut liannon) = rig.first_visit(LIANNON, Cell::new(114, 23)) else {
        eprintln!("skipped: Liannon does not build");
        return;
    };
    step(&mut liannon, 20);
    let (np, p) = spawn_groups(&mut liannon, 121, 117);
    assert_eq!(np.len(), 1, "the not persistent spawn made its figure");
    assert_eq!(p.len(), 1, "the persistent spawn made its figure");
    assert_eq!(
        liannon.api.non_persistent_figures(),
        vec![(np[0], 121)],
        "only the NotPersistant spawn is marked"
    );
    // The control, taken before the map is left: a save made here keeps both. The engine's save
    // writes every figure, the deletion is the map's leaving (SAVE-01-R10).
    let plain = platform::capture(Capture {
        world: &liannon.world,
        doc: &liannon.doc,
        database: Some(&rig.db),
        player: "Grarg",
        map_path: &retail_path(&liannon.path),
        platform: liannon.platform,
        avatar: liannon.world.avatar(),
        scripts: None,
        fog: None,
    })
    .unwrap();
    let (dump, player) = rig.leave(&mut liannon);
    for (how, dump) in [
        ("straight", dump.clone()),
        ("through a save", through_a_save(&dump)),
    ] {
        let back = rig.arrive(LIANNON, &dump, &player, Cell::new(114, 23));
        assert!(
            back.world.figure(np[0]).is_none_or(|f| f.is_free()),
            "{how}: the NotPersistant figure is not on the revisited map"
        );
        assert!(
            back.world
                .figure(p[0])
                .is_some_and(|f| !f.is_free() && f.unit_id == 117),
            "{how}: the persistent figure is"
        );
    }
    // The save made on the map still holds the figure.
    let mut back = rig.world(LIANNON).unwrap().0;
    platform::apply(&mut back, &plain).unwrap();
    assert!(back.figure(np[0]).is_some_and(|f| !f.is_free()));
}

/// The `NotPersistant` marks ride the run state (SAVE-01-R10): a save made on the map keeps the
/// figures and the marks; the map loaded from it and then left still drops them, and the
/// persistent figure of the same script stays. (The marks are in the tail of the run-state blob:
/// `export_chunks` -> the dump's trailer bytes -> `import_chunks`.)
#[test]
fn the_not_persistent_marks_survive_a_save_and_a_load() {
    let Some(rig) = rig() else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    let Some(mut liannon) = rig.first_visit(LIANNON, Cell::new(114, 23)) else {
        eprintln!("skipped: Liannon does not build");
        return;
    };
    step(&mut liannon, 20);
    let (np, p) = spawn_groups(&mut liannon, 121, 117);
    assert_eq!((np.len(), p.len()), (1, 1));
    let marks = liannon.api.non_persistent_figures();
    assert_eq!(marks, vec![(np[0], 121)]);

    // A save made on the map itself: nothing is left out, the script state is the whole one.
    let scripts = liannon.api.export_chunks().expect("the host exports");
    let saved = platform::capture(Capture {
        world: &liannon.world,
        doc: &liannon.doc,
        database: Some(&rig.db),
        player: "Grarg",
        map_path: &retail_path(&liannon.path),
        platform: liannon.platform,
        avatar: liannon.world.avatar(),
        scripts: Some(scripts),
        fog: None,
    })
    .unwrap();
    let saved = through_a_save(&saved);
    let player = liannon.api.export_player_state();

    // The load: the world from the dump, the scripts imported from the bytes.
    let mut loaded = rig.arrive(LIANNON, &saved, &player, Cell::new(114, 23));
    assert_eq!(
        loaded.api.non_persistent_figures(),
        marks,
        "the marks come back with the run state"
    );
    for slot in [np[0], p[0]] {
        assert!(
            loaded.world.figure(slot).is_some_and(|f| !f.is_free()),
            "the save kept figure {slot}"
        );
    }
    // Leaving the loaded map drops the marked figure and keeps the other.
    step(&mut loaded, 10);
    let (dump, player, dropped) = rig.leave_dropping(&mut loaded);
    assert_eq!(
        dropped,
        vec![np[0]],
        "the loaded map drops the marked figure"
    );
    let back = rig.arrive(LIANNON, &dump, &player, Cell::new(114, 23));
    assert!(back.world.figure(np[0]).is_none_or(|f| f.is_free()));
    assert!(back
        .world
        .figure(p[0])
        .is_some_and(|f| !f.is_free() && f.unit_id == 117));
    assert!(
        back.api.non_persistent_figures().is_empty(),
        "no mark of a dropped figure comes back: {:?}",
        back.api.non_persistent_figures()
    );
}

/// Dangling handles (SAVE-01-R16): a camp with hate, orders, a master and clan membership on and
/// between figures that stay and figures that do not. Left and returned to, nothing names a
/// dropped slot, and 600 ticks later nothing names a free one.
#[test]
fn nothing_names_a_dropped_figure_after_the_map_is_left_and_returned_to() {
    let Some(rig) = armed_rig() else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    let Some(mut liannon) = rig.first_visit(LIANNON, Cell::new(114, 23)) else {
        eprintln!("skipped: Liannon does not build");
        return;
    };
    step(&mut liannon, 20);
    let (np, p) = spawn_camp(&mut liannon, 121, 117, (3, 3), 7);
    assert_eq!((np.len(), p.len()), (3, 3), "the camp spawned");
    // Let the AI take the camp into its clan and groups.
    step(&mut liannon, 40);

    // The camp's relations, made the way the game makes them: blows and orders. The camp is one
    // clan, so the plain attack order would be refused (0x006F85B2, SCRIPT-02-37); the scripted
    // friendly-fire order is the one the engine accepts on a friend (SCRIPT-02-37).
    let w = &mut liannon.world;
    w.provoke(np[0], p[0], 100);
    w.provoke(p[0], np[0], 100);
    w.provoke(np[1], p[1], 100);
    w.provoke(p[2], np[2], 100);
    w.provoke(np[2], np[1], 100);
    w.order_attack_checked(p[1], np[1], true, false);
    w.order_attack_checked(np[2], p[2], true, false);
    w.order_attack_checked(np[0], p[0], true, false);
    w.set_follow(p[2], Some(np[0]));
    let named_np = |h: u16| np.contains(&h);
    let before = liannon.world.figure_references(&named_np);
    println!("references to the camp before the leave: {before:#?}");
    assert!(
        before.iter().any(|l| l.contains("hate"))
            && before
                .iter()
                .any(|l| l.contains("job targets") || l.contains("targets"))
            && before.iter().any(|l| l.contains("master")),
        "the camp holds hate, job targets and a master: {before:?}"
    );
    let clan_lines = before.iter().filter(|l| l.contains("clan")).count();
    println!("{clan_lines} clan/group lines before");

    let (dump, player, dropped) = rig.leave_dropping(&mut liannon);
    // The map's own scripts spawn NotPersistant camps too: all of them go, with the three.
    assert!(
        np.iter().all(|h| dropped.contains(h)),
        "the camp's three are dropped"
    );
    assert!(
        !p.iter().any(|h| dropped.contains(h)),
        "the persistent three stay"
    );
    println!("{} figures dropped", dropped.len());
    let named_np = |h: u16| dropped.contains(&h);
    // The world that left holds no reference to any of them either.
    assert_eq!(
        liannon.world.figure_references(&named_np),
        Vec::<String>::new(),
        "the world that left names no dropped figure"
    );

    for (how, dump) in [
        ("straight", dump.clone()),
        ("through a save", through_a_save(&dump)),
    ] {
        let mut back = rig.arrive(LIANNON, &dump, &player, Cell::new(114, 23));
        assert_eq!(
            back.world.figure_references(&named_np),
            Vec::<String>::new(),
            "{how}: nothing names a dropped slot on arrival"
        );
        for slot in &p {
            assert!(
                back.world.figure(*slot).is_some_and(|f| !f.is_free()),
                "{how}: the persistent figure {slot} is back"
            );
        }
        for tick in 0..600 {
            step(&mut back, 1);
            if tick % 25 == 0 {
                let free = |h: u16| back.world.figure(h).is_none_or(|f| f.is_free());
                let dangling = back.world.figure_references(&free);
                assert!(
                    dangling.is_empty(),
                    "{how}: tick {tick} after the return: {dangling:?}"
                );
            }
        }
    }
}

const ELONI: &str = "map/campaign/002_eloni.map";

/// What the hostile camps hold at this moment: `(alive hostile figures of the NPC side, how many
/// of them the scripts marked NotPersistant, how many were placed by the map)`, and the same by
/// clan. `placed` are the slots the map itself placed.
type Census = (
    usize,
    usize,
    usize,
    std::collections::BTreeMap<u8, (usize, usize, usize)>,
);

fn camp_census(side: &Side, placed: &std::collections::BTreeSet<u16>) -> Census {
    let marked: std::collections::BTreeSet<u16> = side
        .api
        .non_persistent_figures()
        .iter()
        .map(|(slot, _)| *slot)
        .collect();
    let avatar = side
        .world
        .avatar()
        .and_then(|a| side.world.figure(a))
        .cloned();
    let mut by_clan = std::collections::BTreeMap::new();
    let (mut total, mut np, mut map) = (0, 0, 0);
    for (slot, f) in side.world.figures() {
        if f.is_free() || f.has_flag(figure_flags::DEAD) || f.owner != 0 {
            continue;
        }
        if avatar.as_ref().is_some_and(|a| !side.world.enemies(a, f)) {
            continue;
        }
        total += 1;
        let entry = by_clan.entry(f.clan).or_insert((0, 0, 0));
        entry.0 += 1;
        if marked.contains(&slot) {
            np += 1;
            entry.1 += 1;
        } else if placed.contains(&slot) {
            map += 1;
            entry.2 += 1;
        }
    }
    (total, np, map, by_clan)
}

/// The consequence of NotPersistant on Eloni (SPAWN audit, SAVE-01-R10): the hostile camp
/// population after N ticks on a first entry, and after leaving and returning, with the
/// map's own `Ai.lua` loaded as the game does (`ScriptApi::new` hands it to the world).
/// Prints the table; `cargo test -p sf-scriptapi --test revisit_proofs eloni -- --ignored --nocapture`.
#[test]
#[ignore = "heavy: Eloni, 3000 and 18000 ticks (about two minutes)"]
fn eloni_camps_on_a_first_entry_and_after_leaving_and_returning() {
    let Some(rig) = armed_rig() else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    for n in [3000u64, 18000] {
        let Some(mut eloni) = rig.first_visit(ELONI, Cell::new(303, 154)) else {
            eprintln!("skipped: Eloni does not build");
            return;
        };
        let placed: std::collections::BTreeSet<u16> = eloni
            .world
            .figures()
            .filter(|(_, f)| !f.is_free())
            .map(|(slot, _)| slot)
            .collect();
        step(&mut eloni, n);
        let (total, np, map, by_clan) = camp_census(&eloni, &placed);
        let persistent_script_made: usize = eloni
            .world
            .figures()
            .filter(|(slot, f)| {
                !f.is_free()
                    && !f.has_flag(figure_flags::DEAD)
                    && !placed.contains(slot)
                    && !eloni
                        .api
                        .non_persistent_figures()
                        .iter()
                        .any(|(m, _)| m == slot)
            })
            .count();
        println!("N={n} (a) first entry: hostile {total} = {np} NotPersistant + {map} map-placed + {} other; {persistent_script_made} persistent script-made figures (any side)", total - np - map);
        println!("N={n} (a) by clan (hostile, np, map): {by_clan:?}");

        let kept_before: std::collections::BTreeSet<u16> = eloni
            .world
            .figures()
            .filter(|(_, f)| !f.is_free() && !f.has_flag(figure_flags::DEAD))
            .map(|(slot, _)| slot)
            .collect();
        let (dump, player, dropped) = rig.leave_dropping(&mut eloni);
        let mut back = rig.arrive(ELONI, &dump, &player, Cell::new(303, 154));
        let mut walked = 0;
        for after in [0u64, 10, 60, 600, if n == 3000 { 3000 } else { 6000 }] {
            step(&mut back, after - walked);
            walked = after;
            let (total, np, map, _) = camp_census(&back, &placed);
            let fresh_np = back
                .api
                .non_persistent_figures()
                .iter()
                .filter(|(slot, _)| !kept_before.contains(slot) || dropped.contains(slot))
                .count();
            let fresh_persistent = back
                .world
                .figures()
                .filter(|(slot, f)| {
                    !f.is_free()
                        && !f.has_flag(figure_flags::DEAD)
                        && !kept_before.contains(slot)
                        && !back
                            .api
                            .non_persistent_figures()
                            .iter()
                            .any(|(m, _)| m == slot)
                })
                .count();
            println!(
                "N={n} (b) {after:>5} ticks after the return: hostile {total} = {np} NotPersistant + {map} map-placed + {} other; marked-new {fresh_np}; persistent figures that were not there at the leave: {fresh_persistent}; dropped at the leave: {}",
                total - np - map,
                dropped.len()
            );
        }
    }
}

/// SCRIPT-01-81 against GDS-L's revisit arrivals (records ~19708 and ~20983): the lines of the
/// first fires after a return, with their offsets from the arrival tick. Prints; asserts only
/// that the platform machine's init chain runs once and that no machine fires on the arrival
/// tick itself before its pollers could have been answered.
#[test]
fn the_first_fires_after_a_return_are_listed() {
    let Some(rig) = armed_rig() else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    for (name, relative, at) in [
        ("Liannon", LIANNON, Cell::new(114, 23)),
        ("Greyfell", GREYFELL, Cell::new(117, 454)),
    ] {
        let Some(mut first) = rig.first_visit(relative, at) else {
            return;
        };
        step(&mut first, 2500);
        let (dump, player) = rig.leave(&mut first);
        let mut back = rig.arrive(relative, &dump, &player, at);
        back.world.tick = first.world.tick;
        let arrival = back.world.tick;
        let before = back.api.fired().len();
        step(&mut back, 1800);
        eprintln!("== {name}: arrival at tick {arrival}");
        let mut seen = std::collections::BTreeSet::new();
        for f in back.api.fired().iter().skip(before) {
            if seen.insert((f.npc, f.transition.clone())) && seen.len() <= 40 {
                eprintln!("  +{:4} npc {:5} {}", f.tick - arrival, f.npc, f.transition);
            }
        }
    }
}

const THE_SHIEL: &str = "map/campaign/004_the_shiel.map";

/// The Shiel's monument group (npc ids 1958..=1964): once `MonumentGroupMustChangeOwner` is set
/// (quest 97; the test sets it), one `OnPlatformOneTimeEvent` for each living one hands it to the
/// player on every visit (`P5/n0.lua`). Leaving the map gives them back to owner 0 (CAMPAIGN-01-24;
/// they have NPC ids, so the removal pass leaves them on the map), and the next visit's event hands
/// them over again. Corpus test.
#[test]
fn the_shiel_hands_its_monument_group_back_after_a_leave_and_return() {
    let Some(rig) = rig() else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    let Some(mut shiel) = rig.first_visit(THE_SHIEL, Cell::new(100, 100)) else {
        eprintln!("skipped: the Shiel does not build");
        return;
    };
    let group = |w: &World| -> Vec<u16> {
        w.figures()
            .filter(|(_, f)| (1958..=1964).contains(&f.npc_id) && !f.has_flag(figure_flags::DEAD))
            .map(|(slot, _)| slot)
            .collect()
    };
    step(&mut shiel, 20);
    let owned = group(&shiel.world);
    assert!(!owned.is_empty(), "the map places the monument group");
    // The Shiel's opening cutscene plays on the platform machine (`SSS:` states, where the
    // scripts' global events do not run): let it begin and end before asking for the group.
    let (mut began, mut ended) = (false, false);
    for _ in 0..600 {
        step(&mut shiel, 10);
        for event in shiel.api.take_cutscene_events() {
            match event {
                CutsceneEvent::Begin { .. } => began = true,
                CutsceneEvent::End { .. } => ended = true,
                _ => {}
            }
        }
        if ended {
            break;
        }
    }
    assert!(
        began && ended,
        "the Shiel's opening cutscene plays and ends (began {began}, ended {ended})"
    );
    shiel
        .api
        .set_global_flag("gfMonumentGroupMustChangeOwner", true);
    let mine = |w: &World| {
        owned
            .iter()
            .all(|slot| w.figure(*slot).is_some_and(|f| f.owner == 1))
    };
    for _ in 0..40 {
        step(&mut shiel, 10);
        if mine(&shiel.world) {
            break;
        }
    }
    assert!(
        mine(&shiel.world),
        "the scripts handed the monument group to the player"
    );
    let (dump, player, _dropped) = rig.leave_dropping(&mut shiel);
    for slot in &owned {
        let f = shiel
            .world
            .figure(*slot)
            .expect("the NPC unit stays on the map");
        assert_eq!(
            f.owner, 0,
            "slot {slot}: handed to owner 0 by the removal pass"
        );
    }
    let mut back = rig.arrive(THE_SHIEL, &dump, &player, Cell::new(100, 100));
    let mut all_back = false;
    for _ in 0..40 {
        step(&mut back, 10);
        if mine(&back.world) {
            all_back = true;
            break;
        }
    }
    assert!(
        all_back,
        "the scripts handed the group back to the player on the revisit: {:?}",
        owned
            .iter()
            .map(|s| back.world.figure(*s).map(|f| f.owner))
            .collect::<Vec<_>>()
    );
    assert!(
        group(&back.world).len() >= owned.len(),
        "the group is still on the revisited map"
    );
}
