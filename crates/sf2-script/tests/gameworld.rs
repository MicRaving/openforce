// SPDX-License-Identifier: GPL-3.0-or-later
//! The script host on the real `sf2-game` world (`SF2-SCRIPT-WORLD`): every answer
//! [`GameWorld`] gives is checked on `p300_westguard` of the Gold install, then the map's
//! machines run for five minutes on it, twice, and must fire the same transitions. The classes of
//! the first script batch - quests, items and goods, dialogs, animations and the boolean flags -
//! must be modelled: none of them may appear in the run's unmodelled count.
//!
//! Skip when `SPELLFORCE2_INSTALL` (the Gold install) is unset.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;

use sf2_data::layers::LayerStack;
use sf2_game::{EntityClass, Product, World};
use sf2_pak::products::Campaign;
use sf2_pak::profile::{Installs, ProductMount};
use sf2_script::runtime::FireEvent;
use sf2_script::{
    Arg, Camera, GameWorld, LookAt, MapBuild, ScriptHost, ScriptMain, ScriptWorld, WalkTarget,
    FOLLOW_MODE, MODELLED_ACTIONS, MODELLED_CONDITIONS, STEPS_PER_SECOND,
};

/// Where a campaign map's files are, from its stem (`p302_...`): the map, its platform script and
/// the savegame patch, in the spelling the script host builds with.
struct MapFiles {
    map: String,
    platform: String,
    patch: String,
    tag: String,
}

impl MapFiles {
    fn of(stem: &str) -> MapFiles {
        let dir = "base\\map\\campaign";
        MapFiles {
            map: format!("{dir}\\{stem}.map"),
            platform: format!("{dir}\\{stem}\\script\\_{stem}.lua"),
            patch: format!("{dir}\\{stem}\\script\\_scriptsavegamepatch.lua"),
            tag: format!("_{stem}"),
        }
    }
}

/// The spelling a script uses, as a lookup key (`SF2-PAK-MOUNT`).
fn normalise(path: &str) -> String {
    let mut s = path.replace('/', "\\");
    while let Some(rest) = s.strip_prefix(".\\") {
        s = rest.to_string();
    }
    s.split('\\')
        .map(|part| part.trim_end_matches([' ', '.']))
        .collect::<Vec<_>>()
        .join("\\")
        .to_ascii_lowercase()
}

/// Shadow Wars on Gold: the product mount, its layer stack and the map's bytes.
struct Gold {
    mount: Rc<ProductMount>,
    stack: Rc<LayerStack>,
    map: Vec<u8>,
    files: MapFiles,
}

fn gold() -> Option<Gold> {
    gold_of("p300_westguard")
}

/// The map whose file name starts with `prefix` (`p302`), when the install has it.
fn gold_with_prefix(prefix: &str) -> Option<Gold> {
    let root = PathBuf::from(std::env::var_os("SPELLFORCE2_INSTALL").filter(|v| !v.is_empty())?);
    let installs = Installs::with_roots(Some(root), None, None);
    let mount = installs.open_campaign(Campaign::ShadowWars).ok()?;
    let stem = mount.mount().keys().into_iter().find_map(|key| {
        let lower = key.to_ascii_lowercase().replace('/', "\\");
        let rest = lower.strip_prefix("base\\map\\campaign\\")?;
        let name = rest.strip_suffix(".map")?;
        (name.starts_with(prefix) && !name.contains('\\')).then(|| name.to_owned())
    })?;
    gold_of(&stem)
}

fn gold_of(stem: &str) -> Option<Gold> {
    let root = PathBuf::from(std::env::var_os("SPELLFORCE2_INSTALL").filter(|v| !v.is_empty())?);
    if !root.is_dir() {
        return None;
    }
    let installs = Installs::with_roots(Some(root), None, None);
    let mount = installs
        .open_campaign(Campaign::ShadowWars)
        .expect("the Gold install mounts");
    let stack = LayerStack::from_mount(&mount).expect("the Gold layers stack");
    let files = MapFiles::of(stem);
    let map = mount.read(&normalise(&files.map)).expect("the map");
    Some(Gold {
        mount: Rc::new(mount),
        stack: Rc::new(stack),
        map,
        files,
    })
}

impl Gold {
    fn world(&self) -> World {
        let map = sf2_map::Map::parse(&self.map).expect("the map parses");
        World::load(&map, &self.stack, Product::Gold).expect("the world loads")
    }

    /// The real world with the layer stack attached, so run-time spawns build their figures
    /// (`SF2-SCRIPT-CMD-SPAWNNPC`).
    fn game_world(&self) -> GameWorld {
        GameWorld::with_stack(self.world(), Rc::clone(&self.stack))
    }

    fn host(&self, seed: u64) -> ScriptHost {
        let mut host = ScriptHost::new(seed);
        let mount = Rc::clone(&self.mount);
        host.set_file_source(move |path| mount.read(&normalise(path)).ok());
        host
    }

    fn build(&self, seed: u64) -> ScriptHost {
        let mut host = self.host(seed);
        let patch = self.mount.contains(&normalise(&self.files.patch));
        let report = host.build_map(&MapBuild {
            platform: &self.files.platform,
            tag: &self.files.tag,
            script_list: false,
            map: &self.files.map,
            map_bytes: Some(&self.map),
            patch: patch.then_some(self.files.patch.as_str()),
        });
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert_eq!(
            report.machines_without_script, 0,
            "every machine names the chunk that built it"
        );
        assert!(report.entities.scripts > 0, "entity scripts ran");
        host
    }
}

#[test]
fn the_world_answers_tags_positions_players_and_vanish() {
    let Some(gold) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut world = GameWorld::new(gold.world());
    let entity = world
        .world()
        .entities()
        .iter()
        .find(|e| e.class == EntityClass::Figure && e.tag.is_some())
        .expect("a tagged figure")
        .clone();
    let tag = entity.tag.clone().unwrap();

    // Existence and life (SF2-SCRIPT-CMD-FIGUREISDEAD): a placed tag lives, an unknown one does not.
    assert!(world.figure_exists(&tag) && world.figure_alive(&tag));
    assert!(!world.figure_exists("no_such_tag") && !world.figure_alive("no_such_tag"));

    // Positions are (x, third float): the map stores (x, height, y) (SF2-SCRIPT-ENTITYSCRIPTS).
    let living: Vec<(f64, f64)> = world.figures_with_tag(&tag);
    assert!(!living.is_empty());
    assert_eq!(
        world.figure_position(&tag),
        Some(living[0]),
        "the first is the first"
    );
    assert!(living.contains(&(f64::from(entity.position[0]), f64::from(entity.position[2]))));
    assert_eq!(world.figure_position("no_such_tag"), None);
    assert!(world.figures_with_tag("no_such_tag").is_empty());

    // Players: the map's rows and linked names, and the map scope.
    let player = world.world().players()[0].name.clone();
    assert!(world.player_exists(&player));
    assert!(world.player_exists(""));
    assert!(!world.player_exists("pl_no_such_player"));

    // FigureVanish removes every entity carrying the tag; a missing tag does nothing.
    let hash = world.world().state_hash();
    world.vanish("no_such_tag");
    assert_eq!(world.vanished(), 0);
    assert_eq!(world.world().state_hash(), hash);
    let carrying = world.world().entities_tagged(&tag).count();
    world.vanish(&tag);
    assert_eq!(world.vanished(), carrying);
    assert!(!world.figure_alive(&tag));
    assert!(world.figure_exists(&tag), "the record stays");
    assert!(world.figures_with_tag(&tag).is_empty());
    assert_eq!(world.figure_position(&tag), None);
    assert_ne!(world.world().state_hash(), hash);
}

#[test]
fn counts_are_minimums_over_the_figures_and_buildings_a_player_owns() {
    // Retires `counts_are_minimums_over_known_players_and_the_map_places_no_owner`: that test
    // asserted that no placed entity has an owner, which was a stand-in for the figure and
    // building records' unread team byte (SF2-MAP-FIGURES M20, SF2-MAP-BUILDINGS M28). The byte
    // is the clan-table team (`SF2-WORLD-OWNERS`), so the counts are real numbers now.
    let Some(gold) = gold() else {
        return;
    };
    let mut world = GameWorld::new(gold.world());
    let figures = |w: &mut GameWorld, name: &str, amount: i32| {
        w.condition(
            "CScriptConditionPlayerFigureCount",
            &[Arg::str(name), Arg::Int(amount)],
        )
    };
    let owned = world
        .world()
        .owned_count("pl_Siebenburg", EntityClass::Figure);
    assert!(owned > 20, "{owned} Siebenburg figures");
    let owned = i32::try_from(owned).unwrap();
    assert!(figures(&mut world, "pl_Siebenburg", owned));
    assert!(!figures(&mut world, "pl_Siebenburg", owned + 1));
    // `default` is the human player (the definitions' default); the human owns nothing placed
    // but the cutscene doubles' neutral team is nobody's.
    assert!(!figures(&mut world, "default", 1));
    assert!(figures(&mut world, "default", 0));
    assert!(world.player_exists("default"));
    // An unknown player is the error case: false, as a variable of an unknown player reads.
    assert!(!figures(&mut world, "pl_no_such_player", 0));
    // Buildings: the player whose team a building names owns it, by building id.
    let (player, id, count) = {
        let building = world
            .world()
            .entities()
            .iter()
            .find(|e| e.class == EntityClass::Building && e.owner.is_some())
            .expect("an owned building");
        let player = building.owner.clone().unwrap();
        let same = world
            .world()
            .entities()
            .iter()
            .filter(|e| {
                e.class == EntityClass::Building
                    && e.owner.as_deref() == Some(player.as_str())
                    && e.kind == building.kind
            })
            .count();
        (player, building.kind, i32::try_from(same).unwrap())
    };
    let exists = |w: &mut GameWorld, amount: i32| {
        w.condition(
            "CScriptConditionPlayerBuildingExists",
            &[
                Arg::str(&player),
                Arg::Int(1),
                Arg::Int(i32::try_from(id).unwrap()),
                Arg::Int(0),
                Arg::Int(amount),
                Arg::Int(1),
            ],
        )
    };
    assert!(exists(&mut world, count));
    assert!(!exists(&mut world, count + 1));
    // A class the world does not model is counted by class (`SF2-SCRIPT-WORLD`). This used to
    // name `CScriptConditionHasManaHealth` and `CScriptActionHealthModify`, which the second
    // script batch answers now (`SF2-SCRIPT-CMD-HASMANAHEALTH`, `-HEALTHMODIFY`), so the test
    // states the same rule with two classes that are still unmodelled.
    assert!(!world.condition(
        "CScriptConditionRaceInCircleRange",
        &[Arg::Int(1), Arg::Int(5), Arg::Int(1), Arg::Int(1)]
    ));
    world.action("CScriptActionFadeIn", &[Arg::str("x")]);
    world.action("CScriptActionFadeIn", &[Arg::str("x")]);
    assert_eq!(
        world.unmodelled()["condition CScriptConditionRaceInCircleRange"],
        1
    );
    assert_eq!(world.unmodelled()["action CScriptActionFadeIn"], 2);
    assert!(!world
        .unmodelled()
        .keys()
        .any(|k| k.contains("PlayerFigureCount")));
}

/// The classes of the first script batch (quests, items and goods, dialogs, animations and the
/// boolean flags) answer from the world's own stores, with the argument shapes the Gold GDS
/// definitions and the p301 trace carry (`SF2-SCRIPT-CMD-*`).
#[test]
fn quests_items_goods_dialogs_and_flags_answer_from_the_world() {
    let Some(gold) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut world = GameWorld::new(gold.world());
    let quest = |world: &mut GameWorld, quest: &str, state: i32| {
        world.condition(
            "CScriptConditionQuestState",
            &[Arg::str("pl_Human"), Arg::str(quest), Arg::Int(state)],
        )
    };

    // Quests: "Prolog" is active on p301 (`QuestSetActive('pl_Human', 'Prolog', 1, 0)`).
    assert!(!quest(&mut world, "Prolog", 99), "unknown before any write");
    world.action(
        "CScriptActionSetQuestState",
        &[
            Arg::str("pl_Human"),
            Arg::str("Prolog"),
            Arg::Int(1),
            Arg::Int(0),
        ],
    );
    assert!(quest(&mut world, "Prolog", 99), "known");
    assert!(quest(&mut world, "Prolog", 1), "active");
    assert!(!quest(&mut world, "Prolog", 2), "not solved");
    world.action(
        "CScriptActionSetQuestState",
        &[
            Arg::str("pl_Human"),
            Arg::str("Prolog"),
            Arg::Int(2),
            Arg::Int(0),
        ],
    );
    assert!(quest(&mut world, "Prolog", 2), "solved");
    assert!(!quest(&mut world, "Prolog", 1));
    // The book is per player, and a player the map does not have writes nothing.
    world.action(
        "CScriptActionSetQuestState",
        &[
            Arg::str("pl_Nobody"),
            Arg::str("Prolog"),
            Arg::Int(1),
            Arg::Int(0),
        ],
    );
    assert!(!world.condition(
        "CScriptConditionQuestState",
        &[Arg::str("pl_Nobody"), Arg::str("Prolog"), Arg::Int(99)]
    ));
    assert_eq!(world.world().quests().len(), 1);

    // Items: `AvatarItemMiscGive('pl_Human', 3, 46, 1)` and the quest system's 999999 clear.
    let has = |world: &mut GameWorld, amount: i32| {
        world.condition(
            "CScriptConditionPlayerHasItem",
            &[
                Arg::str("pl_Human"),
                Arg::Int(3),
                Arg::Int(46),
                Arg::Int(amount),
                Arg::Int(1),
                Arg::Int(1),
            ],
        )
    };
    assert!(!has(&mut world, 1));
    world.action(
        "CScriptActionPlayerGiveItem",
        &[Arg::str("pl_Human"), Arg::Int(3), Arg::Int(46), Arg::Int(1)],
    );
    assert!(has(&mut world, 1));
    assert!(!has(&mut world, 2));
    world.action(
        "CScriptActionPlayerTakeItem",
        &[
            Arg::str("pl_Human"),
            Arg::Int(3),
            Arg::Int(46),
            Arg::Int(999_999),
        ],
    );
    assert!(!has(&mut world, 1));

    // Goods: signed, the "Take" macros negate the number (`ktNegativeAmountParam`).
    world.action(
        "CScriptActionPlayerTransferGood",
        &[Arg::str("pl_Human"), Arg::Int(5), Arg::Int(300)],
    );
    assert_eq!(world.world().inventory().good("pl_Human", 5), 300);
    world.action(
        "CScriptActionPlayerTransferGood",
        &[Arg::str("pl_Human"), Arg::Int(5), Arg::Int(-1000)],
    );
    assert_eq!(world.world().inventory().good("pl_Human", 5), 0);

    // A playerkit transfer is accepted once: it hands the kit's building to the player and is
    // recorded with its player and kit name (`SF2-WORLD-KIT`). A second call is a no-op.
    let kit_building = world
        .world()
        .kits()
        .kit("pk_PlayerBuilding2")
        .unwrap()
        .members()[0]
        .id();
    assert_ne!(
        world.world().entity(kit_building).unwrap().owner.as_deref(),
        Some("pl_Human")
    );
    world.action(
        "CScriptActionTransferPlayerkit",
        &[Arg::str("pl_Human"), Arg::str("pk_PlayerBuilding2")],
    );
    assert_eq!(
        world.world().entity(kit_building).unwrap().owner.as_deref(),
        Some("pl_Human")
    );
    assert_eq!(
        world.world().script_flags().kits(),
        [("pl_Human".to_string(), "pk_PlayerBuilding2".to_string())]
    );
    world.action(
        "CScriptActionTransferPlayerkit",
        &[Arg::str("pl_Human"), Arg::str("pk_PlayerBuilding2")],
    );
    assert_eq!(
        world.world().script_flags().kits(),
        [("pl_Human".to_string(), "pk_PlayerBuilding2".to_string())],
        "the kit was destroyed by the first transfer"
    );

    // Dialogs: the entity's type word and switch, then one conversation.
    world.action("CScriptActionSetDialog", &[Arg::str("Einar"), Arg::Int(2)]);
    assert_eq!(world.world().dialogs().kind("Einar"), 2);
    world.action(
        "CScriptActionDialogEnable",
        &[Arg::str("Einar"), Arg::Int(0)],
    );
    assert_eq!(world.world().dialogs().enabled("Einar"), Some(false));
    let started = |world: &mut GameWorld| {
        world.condition(
            "CScriptConditionDialogStarted",
            &[Arg::str("pl_Human"), Arg::str("Einar")],
        )
    };
    let stopped = |world: &mut GameWorld| {
        world.condition(
            "CScriptConditionDialogStopped",
            &[Arg::str("pl_Human"), Arg::str("Einar")],
        )
    };
    assert!(!started(&mut world) && !stopped(&mut world));
    world.begin_dialog("pl_Human", "Einar");
    assert!(started(&mut world));
    world
        .world_mut()
        .dialogs_mut()
        .select("pl_Human", "Einar", 100);
    assert!(world.condition(
        "CScriptConditionDialogSelected",
        &[Arg::str("pl_Human"), Arg::str("Einar"), Arg::Int(100)]
    ));
    world.action(
        "CScriptActionDialogRequestEnd",
        &[Arg::str("pl_Human"), Arg::str("Einar")],
    );
    assert!(!started(&mut world));
    assert!(stopped(&mut world));

    // Animations: once and looped, with the `.ska` path the trace carries.
    world.action(
        "CScriptActionPlayOneTimeAnim",
        &[
            Arg::str("pl_HumanAvatar"),
            Arg::str("base/gfx/figures/hero/figure_hero_male_emote_kneel_hold.ska"),
        ],
    );
    world.action(
        "CScriptActionPlayOneTimeAnim",
        &[
            Arg::str("CS_H_01_Worker_01"),
            Arg::str("base/gfx/figures/fraction_1/figure_human_worker_build.ska"),
            Arg::Int(1),
        ],
    );
    let anims: Vec<(String, bool)> = world
        .world()
        .script_flags()
        .anims()
        .iter()
        .map(|anim| (anim.tag.clone(), anim.looped))
        .collect();
    assert_eq!(
        anims,
        [
            ("pl_HumanAvatar".to_string(), false),
            ("CS_H_01_Worker_01".to_string(), true)
        ]
    );

    // The boolean flags: portals, platform travel, figure swapping, fog of war.
    world.action("CScriptActionPortalEnable", &[Arg::str("Portal_Norimar")]);
    assert_eq!(
        world.world().script_flags().portal("Portal_Norimar"),
        Some(true)
    );
    world.action("CScriptActionPortalDisable", &[Arg::str("Portal_Norimar")]);
    assert_eq!(
        world.world().script_flags().portal("Portal_Norimar"),
        Some(false)
    );
    world.action("CScriptActionPlatformTravelEnable", &[Arg::Int(0)]);
    assert_eq!(world.world().script_flags().travel(), Some(false));
    world.action(
        "CScriptActionFigureSetUnswappable",
        &[Arg::str("Hydra"), Arg::Int(1)],
    );
    assert!(!world.world().script_flags().swappable("Hydra"));
    world.action(
        "CScriptActionFOWDiscover",
        &[
            Arg::Int(0),
            Arg::Int(435),
            Arg::Int(575),
            Arg::Int(45),
            Arg::Int(7),
            Arg::Int(0),
        ],
    );
    world.action(
        "CScriptActionFOWDiscover",
        &[
            Arg::Int(14),
            Arg::str("LyasHouse"),
            Arg::Int(5),
            Arg::Int(137),
            Arg::Int(0),
        ],
    );
    assert_eq!(world.world().script_flags().reveals(0).len(), 1);
    assert_eq!(world.world().script_flags().reveals(14).len(), 1);

    // Every class of the batch is modelled: none of them is counted as unmodelled.
    let batch = [
        "CScriptConditionQuestState",
        "CScriptConditionPlayerHasItem",
        "CScriptConditionDialogStarted",
        "CScriptConditionDialogSelected",
        "CScriptConditionDialogStopped",
        "CScriptActionSetQuestState",
        "CScriptActionPlayerGiveItem",
        "CScriptActionPlayerTakeItem",
        "CScriptActionPlayerTransferGood",
        "CScriptActionTransferPlayerkit",
        "CScriptActionSetDialog",
        "CScriptActionDialogEnable",
        "CScriptActionDialogRequestEnd",
        "CScriptActionPlayOneTimeAnim",
        "CScriptActionFigureSetUnswappable",
        "CScriptActionPortalEnable",
        "CScriptActionPortalDisable",
        "CScriptActionPlatformTravelEnable",
        "CScriptActionFOWDiscover",
    ];
    for class in batch {
        assert!(
            !world.unmodelled().keys().any(|key| key.ends_with(class)),
            "{class} is modelled"
        );
    }
}

#[test]
fn the_avatar_tags_answer_after_a_campaign_start() {
    let Some(gold) = gold() else {
        return;
    };
    // Before the start: the map places no avatar and no hero, so the tags are dead.
    let mut world = GameWorld::new(gold.world());
    assert!(!world.figure_alive("pl_HumanAvatar"));
    assert!(!world.figure_exists("pl_HumanAvatar"));
    // After it: the avatar is alive for the human player and the world answers its position.
    let mut started = gold.world();
    let made = started.start_campaign(&gold.stack, 26, Some([200.0, 200.0]));
    assert_eq!(made.len(), 1);
    let mut world = GameWorld::new(started);
    assert!(world.figure_alive("pl_HumanAvatar"));
    assert_eq!(
        world.figure_position("pl_HumanAvatar"),
        Some((200.0, 200.0))
    );
    assert!(world.condition(
        "CScriptConditionPlayerFigureCount",
        &[Arg::str("default"), Arg::Int(1)]
    ));
    // Heroes are not part of the start: their scripts add them.
    assert!(!world.figure_alive("pl_HumanHeroBor"));
}

#[test]
fn the_script_clock_is_the_worlds_tick() {
    let Some(gold) = gold() else {
        return;
    };
    let mut world = GameWorld::new(gold.world());
    let mut main = ScriptMain::new(1);
    assert_eq!(world.clock(), Some(1), "the first step is 1");
    for step in 1..=25u64 {
        world.step(&mut main);
        assert_eq!(main.now, step);
        assert_eq!(world.world().tick(), step);
    }
    // A world that is already running hands its own clock to the timers.
    let mut later = GameWorld::new(gold.world());
    for _ in 0..40 {
        later.world_mut().step();
    }
    later.step(&mut main);
    assert_eq!(main.now, 41);
    assert_eq!(later.world().tick(), 41);
}

/// What one five-minute run of p300 produced.
struct Run {
    fires: Vec<FireEvent>,
    distinct: usize,
    script_hash: u64,
    world_hash: u64,
    vanished: usize,
    unmodelled: std::collections::BTreeMap<String, u64>,
}

fn run_p300(gold: &Gold, steps: u64) -> Run {
    let host = gold.build(0x5F32_0001);
    let mut world = gold.game_world();
    let mut main = host.main.borrow_mut();
    main.record_fires = true;
    world.run(&mut main, steps);
    assert_eq!(world.world().tick(), steps);
    assert_eq!(main.now, steps, "timers ran on the world's tick");
    Run {
        fires: main.fire_log.clone(),
        distinct: main.fired_transitions.len(),
        script_hash: main.state_hash(),
        world_hash: world.world().state_hash(),
        vanished: world.vanished(),
        unmodelled: world.unmodelled().clone(),
    }
}

/// Builds p300's machines twice and runs 3,000 steps on the real world each time: about 3 s per
/// run in the dev profile, so it is a normal test (the brief's rule: heavy only past 30 s).
#[test]
fn p300_runs_five_minutes_on_the_real_world_deterministically() {
    let Some(gold) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let steps = 300 * STEPS_PER_SECOND;
    let first = run_p300(&gold, steps);
    let second = run_p300(&gold, steps);
    assert_eq!(
        first.fires, second.fires,
        "the same transitions fire in the same order"
    );
    assert_eq!(first.script_hash, second.script_hash);
    assert_eq!(first.world_hash, second.world_hash);
    assert_eq!(first.unmodelled, second.unmodelled);
    let machines: BTreeSet<u32> = first.fires.iter().map(|f| f.machine).collect();
    println!(
        "p300 on the real world, {steps} steps: {} fires, {} distinct transitions over {} machines, \
         {} entities vanished",
        first.fires.len(),
        first.distinct,
        machines.len(),
        first.vanished
    );
    println!("unmodelled calls: {:#?}", first.unmodelled);
    // Every class this adapter models is answered: a modelled class that still shows up in the
    // count is a class wired in name only (`MODELLED_CONDITIONS`, `MODELLED_ACTIONS`).
    for class in MODELLED_CONDITIONS.iter().chain(MODELLED_ACTIONS.iter()) {
        assert!(
            !first.unmodelled.keys().any(|key| key.ends_with(class)),
            "{class} is modelled but was counted as unmodelled"
        );
    }
    // The recording world's null bound (every figure alive, every unmodelled condition false) is 179
    // distinct transitions in 3,000 steps and the optimistic bound (every unmodelled condition
    // true) is 542 (`target/sf2-effort/sf2host/REPORT.md`); a world that answers more of the truth
    // lies between them (SF2-SCRIPT-WORLD: 339 measured).
    assert!(
        (179..=542).contains(&first.distinct),
        "{} distinct transitions outside the null/optimistic bounds",
        first.distinct
    );
}

/// The P302 map's run on the real world: the same shape as p300's, with the campaign start the
/// owner's trace of P302 begins with (the avatar exists before the map's scripts run).
#[test]
fn p302_runs_five_minutes_on_the_real_world_deterministically() {
    let Some(gold) = gold_with_prefix("p302") else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set or has no p302");
        return;
    };
    let run = |gold: &Gold| {
        let host = gold.build(0x5F32_0002);
        let mut started = gold.world();
        started.start_campaign(&gold.stack, 26, Some([100.0, 100.0]));
        let mut world = GameWorld::with_stack(started, Rc::clone(&gold.stack));
        let mut main = host.main.borrow_mut();
        main.record_fires = true;
        let steps = 300 * STEPS_PER_SECOND;
        world.run(&mut main, steps);
        (
            main.fire_log.clone(),
            main.fired_transitions.len(),
            main.state_hash(),
            world.world().state_hash(),
            world.unmodelled().clone(),
        )
    };
    let first = run(&gold);
    let second = run(&gold);
    assert_eq!(
        first.0, second.0,
        "the same transitions fire in the same order"
    );
    assert_eq!((first.2, first.3), (second.2, second.3));
    assert_eq!(first.4, second.4);
    println!(
        "p302 on the real world, 3000 steps: {} fires, {} distinct transitions",
        first.0.len(),
        first.1
    );
    println!("unmodelled calls: {:#?}", first.4);
    assert!(first.1 > 0, "something fires");
}

/// P302's machines add and spawn their heroes (`SF2-SCRIPT-CMD-HEROES`): the hero classes are
/// answered, and a hero in the roster (as P301 leaves Bor and Lya) gets its figure.
#[test]
fn p302_scripts_spawn_the_rostered_heroes() {
    let Some(gold) = gold_with_prefix("p302") else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set or has no p302");
        return;
    };
    let host = gold.build(0x5F32_0002);
    let mut started = gold.world();
    started.start_campaign(&gold.stack, 26, Some([100.0, 100.0]));
    for hero in [8, 9] {
        started
            .add_hero(&gold.stack, "pl_Human", hero)
            .expect("Bor and Lya");
    }
    assert!(started.living_tagged("pl_HumanHeroBor").next().is_none());
    let mut world = GameWorld::with_stack(started, Rc::clone(&gold.stack));
    let mut main = host.main.borrow_mut();
    world.run(&mut main, 300 * STEPS_PER_SECOND);
    let unmodelled = world.unmodelled();
    println!("unmodelled calls: {unmodelled:#?}");
    for class in ["CScriptActionSpawnHero", "CScriptActionPlayerHeroAdd"] {
        assert!(
            !unmodelled.keys().any(|key| key.ends_with(class)),
            "{class}"
        );
    }
    let rpg = world.world().player_rpg("pl_Human").expect("a roster");
    for hero in rpg.heroes.values() {
        println!(
            "hero {} level {} at {:?}",
            hero.template,
            hero.level,
            world.world().figure_of("pl_Human", hero.sheet.unit)
        );
    }
    for tag in ["pl_HumanHeroBor", "pl_HumanHeroLya"] {
        assert!(world.world().living_tagged(tag).next().is_some(), "{tag}");
    }
}

/// The hero commands as the definitions pass them: add, spawn at a point and at an entity, the
/// equipment, skill and level conditions, and removal.
#[test]
fn the_hero_commands_and_conditions_answer_from_the_roster() {
    let Some(gold) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut started = gold.world();
    started.start_campaign(&gold.stack, 26, Some([100.0, 100.0]));
    let mut world = GameWorld::with_stack(started, Rc::clone(&gold.stack));
    let human = || Arg::str("pl_Human");
    let spawn = [
        human(),
        Arg::str("NightSong"),
        Arg::Num(287.0),
        Arg::Num(34.0),
        Arg::Num(1.0),
    ];
    world.action("CScriptActionSpawnHero", &spawn);
    assert!(
        !world.figure_alive("pl_HumanNightsong"),
        "not in the roster"
    );
    world.action("CScriptActionPlayerHeroAdd", &[human(), Arg::Int(25)]);
    assert!(!world.figure_alive("pl_HumanNightsong"), "no figure yet");
    world.action("CScriptActionSpawnHero", &spawn);
    assert_eq!(
        world.figure_position("pl_HumanNightsong"),
        Some((287.0, 34.0))
    );
    world.action("CScriptActionPlayerHeroAdd", &[human(), Arg::Int(8)]);
    world.action(
        "CScriptActionSpawnHero",
        &[
            human(),
            Arg::str("HeroBor"),
            Arg::str("pl_HumanAvatar"),
            Arg::Num(0.0),
        ],
    );
    assert!(world.figure_alive("pl_HumanHeroBor"));

    let item = |name: &str, id: i32| [human(), Arg::str(name), Arg::Int(id)];
    assert!(world.condition("CScriptConditionHeroHasItemEquipped", &item("HeroBor", 9)));
    assert!(!world.condition("CScriptConditionHeroHasItemEquipped", &item("HeroBor", 173)));
    assert!(world.condition(
        "CScriptConditionTutorialAvatarHasItemEquipped",
        &[human(), Arg::Int(173)]
    ));
    assert!(world.condition(
        "CScriptConditionTutorialAvatarHasSkill",
        &[human(), Arg::Int(5)]
    ));
    assert!(!world.condition(
        "CScriptConditionTutorialAvatarHasSkill",
        &[human(), Arg::Int(6)]
    ));
    assert!(world.condition(
        "CScriptConditionTutorialAvatarHasMinLevel",
        &[human(), Arg::Int(1)]
    ));
    let left = [human(), Arg::Int(0), Arg::Int(1)];
    assert!(!world.condition("CScriptConditionTutorialGetSkillPointsLeft", &left));
    // The item search looks at what is worn (`searchEquipment`, `searchHeroEquipment`).
    let has = |avatar: i32, heroes: i32| {
        [
            human(),
            Arg::Int(1),
            Arg::Int(9),
            Arg::Int(1),
            Arg::Int(avatar),
            Arg::Int(heroes),
        ]
    };
    assert!(world.condition("CScriptConditionPlayerHasItem", &has(0, 1)));
    assert!(!world.condition("CScriptConditionPlayerHasItem", &has(1, 0)));

    world.action(
        "CScriptActionPlayerHeroRemove",
        &[human(), Arg::str("Nightsong")],
    );
    assert!(!world.figure_alive("pl_HumanNightsong"));
    assert!(world.unmodelled().is_empty(), "{:?}", world.unmodelled());
}

/// p300 on the real world with the campaign start (the avatar alive before the scripts run): it
/// must stay inside the null/optimistic bounds and replay identically.
#[test]
fn p300_with_the_avatar_runs_deterministically_inside_the_bounds() {
    let Some(gold) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let run = |gold: &Gold| {
        let host = gold.build(0x5F32_0001);
        let mut started = gold.world();
        started.start_campaign(&gold.stack, 26, Some([100.0, 100.0]));
        let mut world = GameWorld::with_stack(started, Rc::clone(&gold.stack));
        let mut main = host.main.borrow_mut();
        main.record_fires = true;
        world.run(&mut main, 300 * STEPS_PER_SECOND);
        (
            main.fire_log.clone(),
            main.fired_transitions.len(),
            world.world().state_hash(),
        )
    };
    let first = run(&gold);
    let second = run(&gold);
    assert_eq!((&first.0, first.2), (&second.0, second.2));
    println!(
        "p300 with the avatar, 3000 steps: {} fires, {} distinct transitions",
        first.0.len(),
        first.1
    );
    assert!((179..=542).contains(&first.1), "{} distinct", first.1);
}

/// The health, mana, job and lever classes of the second script batch answer from the world's own
/// state, with the argument shapes the Gold GDS definitions and the p301/p302 trace carry
/// (`SF2-SCRIPT-CMD-HASMANAHEALTH`, `-HEALTHMODIFY`, `-FIGUREHASJOB`, `-LEVERSTATE`).
#[test]
fn health_mana_jobs_and_levers_answer_from_the_world() {
    let Some(gold) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut world = gold.game_world();
    let figure = world
        .world()
        .entities()
        .iter()
        .find(|e| e.class == EntityClass::Figure && e.stats.is_some() && e.tag.is_some())
        .cloned()
        .expect("a tagged figure with stats");
    let tag = figure.tag.clone().unwrap();
    let max = figure.stats.as_ref().unwrap().health_aspect.max();
    let health = |world: &mut GameWorld, percent: i32, kind: i32| {
        world.condition(
            "CScriptConditionHasManaHealth",
            &[Arg::str(&tag), Arg::Int(percent), Arg::Int(kind)],
        )
    };
    assert!(
        health(&mut world, 100, 0),
        "a fresh figure is at full health"
    );
    // `FigureHealthSubtract{Tag, Percent}`: subtract 50 % of the maximum
    // (`CScriptActionHealthModify('Worker5', 2, 6, 0)` in the trace).
    world.action(
        "CScriptActionHealthModify",
        &[Arg::str(&tag), Arg::Int(2), Arg::Int(50), Arg::Int(0)],
    );
    let current = world
        .world()
        .entities_tagged(&tag)
        .find(|e| e.stats.is_some())
        .and_then(|e| e.stats.as_ref())
        .map(|s| s.health)
        .unwrap();
    assert!((current - max * 0.5).abs() < 1.0, "{current} of {max}");
    assert!(health(&mut world, 50, 0), "half is at least 50 %");
    assert!(!health(&mut world, 51, 0), "half is not 51 %");
    // The mana pool asks kind 1 (the same figure's mana is untouched, so full).
    assert!(health(&mut world, 100, 1));
    // `FigureHealthSet{Tag, Percent}`: the assign is applied as the change that reaches it.
    world.action(
        "CScriptActionHealthModify",
        &[Arg::str(&tag), Arg::Int(0), Arg::Int(25), Arg::Int(0)],
    );
    assert!(health(&mut world, 25, 0) && !health(&mut world, 26, 0));
    // `FigureHealthAdd` cannot pass the maximum, and subtracting 200 % kills: the world's death
    // rule then makes `FigureIsAlive` false (`SF2-RULES-A-APPLY`).
    world.action(
        "CScriptActionHealthModify",
        &[Arg::str(&tag), Arg::Int(1), Arg::Int(200), Arg::Int(0)],
    );
    assert!(health(&mut world, 100, 0));
    let dying = world
        .world()
        .entities()
        .iter()
        .find(|e| e.tag.as_deref() == Some(tag.as_str()) && e.stats.is_some())
        .map(|e| e.id)
        .unwrap();
    world.action(
        "CScriptActionHealthModify",
        &[Arg::str(&tag), Arg::Int(2), Arg::Int(200), Arg::Int(0)],
    );
    assert!(!world.figure_alive(&tag), "0 health is dead");
    assert!(!world.condition(
        "CScriptConditionHasManaHealth",
        &[Arg::str(&tag), Arg::Int(0), Arg::Int(0)]
    ));
    let _ = dying;

    // `FigureIsIdle{Tag}` -> `CScriptConditionFigureHasJob(tag, 0)`: an untouched figure is idle.
    let idle_tag = world
        .world()
        .entities()
        .iter()
        .find(|e| e.class == EntityClass::Figure && e.alive && e.tag.is_some())
        .and_then(|e| e.tag.clone())
        .unwrap();
    assert!(world.condition(
        "CScriptConditionFigureHasJob",
        &[Arg::str(&idle_tag), Arg::Int(0)]
    ));
    // A job id the world does not run is false.
    assert!(!world.condition(
        "CScriptConditionFigureHasJob",
        &[Arg::str(&idle_tag), Arg::Int(5)]
    ));

    // Levers: `LeverSetEnabled`, `LeverSetOn` / `LeverSetOff`, then `LeverIsOn` / `GateIsOpen`
    // (`ktLeverOnConstant` 1, `ktLeverOffConstant` 0; `GdsparamsMisc.lua`).
    assert!(!world.condition(
        "CScriptConditionLeverState",
        &[Arg::str("Gate3"), Arg::Int(1)]
    ));
    world.action(
        "CScriptActionLeverEnable",
        &[Arg::str("Gate3"), Arg::Int(0)],
    );
    world.action(
        "CScriptActionLeverSwitchState",
        &[Arg::str("Gate3"), Arg::Int(0)],
    );
    assert_eq!(world.world().levers().enabled("Gate3"), Some(false));
    assert!(world.condition(
        "CScriptConditionLeverState",
        &[Arg::str("Gate3"), Arg::Int(0)]
    ));
    world.action(
        "CScriptActionLeverSwitchState",
        &[Arg::str("Gate3"), Arg::Int(1)],
    );
    assert!(world.condition(
        "CScriptConditionLeverState",
        &[Arg::str("Gate3"), Arg::Int(1)]
    ));
    // Every class of the batch is modelled: none of them is counted as unmodelled.
    for class in [
        "CScriptConditionHasManaHealth",
        "CScriptConditionFigureHasJob",
        "CScriptConditionLeverState",
        "CScriptActionHealthModify",
        "CScriptActionLeverEnable",
        "CScriptActionLeverSwitchState",
    ] {
        assert!(
            !world.unmodelled().keys().any(|key| key.ends_with(class)),
            "{class} is modelled"
        );
    }
}

/// `SpawnNPC` / `SpawnRTS` build figures from the parameters, `PlaceObject` / `ChangeObject`
/// place and retype objects, and the NPC respawn forms recreate the tag's own record
/// (`SF2-SCRIPT-CMD-SPAWNNPC`, `-OBJECTSPAWN`, `-OBJECTVANISH`).
#[test]
fn spawns_place_figures_and_objects_from_their_parameters() {
    let Some(gold) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut world = gold.game_world();
    // A real unit id of each table, from the product's own database (`SF2-DB-UNITID`).
    let first_unit = |chunk: u16| {
        gold.stack
            .iter_chunk(chunk)
            .find_map(|resolved| sf2_data::UnitBase::of(resolved.record)?.id())
            .expect("a unit of the table")
    };
    let npc_unit = first_unit(9005);
    let rts_unit = first_unit(9006);
    let player = world.world().players()[0].name.clone();
    // The NPC form names a team; a team that links a player gives the figure that owner
    // (`SF2-WORLD-OWNERS`), a team that links nobody (`tm_Neutral`) gives none.
    let (team, team_player) = world
        .world()
        .teams()
        .iter()
        .find_map(|entry| {
            entry
                .links
                .first()
                .map(|link| (entry.name.clone(), link.player.clone()))
        })
        .expect("a team with a linked player");

    // `FigureNpcSpawn{UnitId, Tag, X, Y}`: (Tag, Level, UnitId, X, Y, Team).
    let before = world.world().entities().len();
    world.action(
        "CScriptActionSpawnNPC",
        &[
            Arg::str("SpawnedNpc"),
            Arg::Int(3),
            Arg::Int(i32::try_from(npc_unit).unwrap()),
            Arg::Int(222),
            Arg::Int(567),
            Arg::str(&team),
        ],
    );
    assert_eq!(world.world().entities().len(), before + 1);
    let npc = world
        .world()
        .living_tagged("SpawnedNpc")
        .next()
        .cloned()
        .expect("the NPC exists");
    assert_eq!(npc.class, EntityClass::Figure);
    assert_eq!(npc.unit.map(|u| u.id), Some(npc_unit));
    assert_eq!(npc.level, 3);
    assert_eq!((npc.position[0], npc.position[2]), (222.0, 567.0));
    assert!(world.figure_alive("SpawnedNpc"));
    assert_eq!(npc.owner.as_deref(), Some(team_player.as_str()));

    // `FigureRtsSpawn{Tag, UnitId, Player, X, Y}`: (Tag, UnitId, Level, Player, X, Y).
    world.action(
        "CScriptActionSpawnRTS",
        &[
            Arg::str("SpawnedRts"),
            Arg::Int(i32::try_from(rts_unit).unwrap()),
            Arg::Int(5),
            Arg::str(&player),
            Arg::Int(200),
            Arg::Int(200),
        ],
    );
    let rts = world
        .world()
        .living_tagged("SpawnedRts")
        .next()
        .cloned()
        .expect("the RTS unit exists");
    assert_eq!(rts.unit.map(|u| u.id), Some(rts_unit));
    assert_eq!(rts.level, 5);
    assert_eq!(rts.owner.as_deref(), Some(player.as_str()));

    // `FigureNpcSpawnLRTA{ToEntity}`: the level word is added to the player's avatar level, at
    // least 1; (Tag, Player, Level, UnitId, X, Y, Team) and (Tag, Player, Level, UnitId,
    // TargetTag, Team) (`src: 0x00A34790 [decomp]`).
    let unit = i32::try_from(npc_unit).unwrap();
    world.action(
        "CScriptActionSpawnNPC",
        &[
            Arg::str("Relative"),
            Arg::str("default"),
            Arg::Int(4),
            Arg::Int(unit),
            Arg::Int(100),
            Arg::Int(101),
            Arg::str(&team),
        ],
    );
    world.action(
        "CScriptActionSpawnNPC",
        &[
            Arg::str("RelativeAt"),
            Arg::str("default"),
            Arg::Int(-20),
            Arg::Int(unit),
            Arg::str("Relative"),
            Arg::str(&team),
        ],
    );
    let relative = |tag: &str| world.world().living_tagged(tag).next().cloned().unwrap();
    let avatar = world.world().avatar_xp("pl_Human").map_or(1, |a| a.level);
    let known = world.world().has_player("pl_Human");
    let expected = if known { avatar + 4 } else { 1 };
    assert_eq!(relative("Relative").level, expected);
    assert_eq!(relative("Relative").unit.map(|u| u.id), Some(npc_unit));
    assert_eq!(relative("RelativeAt").level, 1, "clamped at 1");
    assert_eq!(
        (
            relative("RelativeAt").position[0],
            relative("RelativeAt").position[2]
        ),
        (100.0, 101.0)
    );
    // `FigureRtsKitSpawnToEntity`: (Tag, Level, TargetTag, UnitId, Kit).
    world.action(
        "CScriptActionSpawnRTS",
        &[
            Arg::str("KitAt"),
            Arg::Int(2),
            Arg::str("Relative"),
            Arg::Int(i32::try_from(rts_unit).unwrap()),
            Arg::str("pk_none"),
        ],
    );
    let kit = world
        .world()
        .living_tagged("KitAt")
        .next()
        .cloned()
        .unwrap();
    assert_eq!((kit.unit.map(|u| u.id), kit.level), (Some(rts_unit), 2));

    // A script-spawned figure is no map record: it does not respawn.
    world.vanish("Relative");
    world.action(
        "CScriptActionSpawnNPC",
        &[Arg::str("Relative"), Arg::Int(50), Arg::Int(60)],
    );
    assert!(!world.figure_alive("Relative"));

    // The respawn form takes the tag's own map record (`src: 0x00A345B0 [decomp]`): vanish a
    // placed figure, then `FigureRespawn{Tag, X, Y}`.
    let placed = world
        .world()
        .entities()
        .iter()
        .find(|e| e.class == EntityClass::Figure && e.alive && e.stats.is_some() && e.tag.is_some())
        .cloned()
        .expect("a placed figure with a tag");
    let placed_tag = placed.tag.clone().unwrap();
    world.vanish(&placed_tag);
    assert!(!world.figure_alive(&placed_tag));
    world.action(
        "CScriptActionSpawnNPC",
        &[Arg::str(&placed_tag), Arg::Int(50), Arg::Int(60)],
    );
    let again = world
        .world()
        .living_tagged(&placed_tag)
        .next()
        .cloned()
        .expect("the NPC is back");
    assert_eq!(again.unit, placed.unit, "same record");
    assert_eq!((again.level, again.team), (placed.level, placed.team));
    assert_eq!((again.position[0], again.position[2]), (50.0, 60.0));
    assert_eq!(world.spawns_skipped(), 0);

    // Objects: `ObjectSpawn` places with its type and position, with or without a tag (the
    // former "an empty tag places nothing" assertion is retired: `src: 0x008637F0 [decomp]` places
    // the object and only the tag aspect depends on the string).
    let objects = world.world().count(EntityClass::Object);
    world.action(
        "CScriptActionPlaceObject",
        &[
            Arg::Int(80),
            Arg::Int(49),
            Arg::Int(620),
            Arg::Num(3.89),
            Arg::str(""),
        ],
    );
    assert_eq!(world.world().count(EntityClass::Object), objects + 1);
    let untagged = world.world().entities().last().cloned().expect("it exists");
    assert_eq!((untagged.kind, untagged.tag), (80, None));
    world.action(
        "CScriptActionPlaceObject",
        &[
            Arg::Int(80),
            Arg::Int(49),
            Arg::Int(620),
            Arg::Num(3.89),
            Arg::str("NewObject"),
        ],
    );
    let object = world
        .world()
        .living_tagged("NewObject")
        .next()
        .cloned()
        .expect("the object exists");
    assert_eq!((object.class, object.kind), (EntityClass::Object, 80));
    assert_eq!((object.position[0], object.position[2]), (49.0, 620.0));
    // `ObjectChange{Tag, ObjectId, X, Y, Direction}` retypes it in place.
    world.action(
        "CScriptActionChangeObject",
        &[
            Arg::str("NewObject"),
            Arg::Int(81),
            Arg::Int(50),
            Arg::Int(621),
            Arg::Int(0),
        ],
    );
    let changed = world
        .world()
        .living_tagged("NewObject")
        .next()
        .cloned()
        .expect("still there");
    assert_eq!(changed.kind, 81);
    assert_eq!((changed.position[0], changed.position[2]), (50.0, 621.0));
    // The same id only turns the object (`src: 0x008627E0`, `0x00816B90 [decomp]`).
    world.action(
        "CScriptActionChangeObject",
        &[
            Arg::str("NewObject"),
            Arg::Int(81),
            Arg::Int(10),
            Arg::Int(10),
            Arg::Num(1.5),
        ],
    );
    let turned = world
        .world()
        .living_tagged("NewObject")
        .next()
        .cloned()
        .expect("still there");
    assert_eq!((turned.position[0], turned.position[2]), (50.0, 621.0));
    assert_eq!(turned.rotation[1], 1.5);
    // `ObjectVanish{Tag}` is the object-id-0 form: it removes the object.
    world.action(
        "CScriptActionChangeObject",
        &[
            Arg::str("NewObject"),
            Arg::Int(0),
            Arg::Num(0.0),
            Arg::Num(0.0),
            Arg::Int(0),
        ],
    );
    assert!(!world.figure_alive("NewObject"));
    for class in [
        "CScriptActionSpawnNPC",
        "CScriptActionSpawnRTS",
        "CScriptActionPlaceObject",
        "CScriptActionChangeObject",
    ] {
        assert!(
            !world.unmodelled().keys().any(|key| key.ends_with(class)),
            "{class} is modelled"
        );
    }
}

/// `AvatarXPGive{Player, Amount}`: the grant is clamped to the table's last row, the avatar levels
/// while `xp >= table[level + 1]` with one point per level, and every hero below `(4L+3)/5` is
/// raised (`SF2-RULES-A-XPTABLE`, `SF2-SCRIPT-CMD-GIVEAVATARXP`).
#[test]
fn avatar_experience_levels_the_avatar_and_raises_the_heroes() {
    let Some(gold) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut started = gold.world();
    started.start_campaign(&gold.stack, 26, Some([100.0, 100.0]));
    let mut world = GameWorld::with_stack(started, Rc::clone(&gold.stack));
    assert!(!world.world().xp_table().is_empty(), "9012 is mounted");
    let hero_unit = gold
        .stack
        .iter_chunk(9049)
        .find_map(|resolved| sf2_data::UnitBase::of(resolved.record)?.id())
        .expect("a hero unit");
    let hero = world
        .world_mut()
        .spawn_figure(
            &gold.stack,
            sf2_game::Spawn {
                unit: sf2_game::UnitRef {
                    id: hero_unit,
                    category: 3,
                },
                level: 1,
                tag: Some("TestHero"),
                owner: Some("pl_Human"),
                at: [110.0, 110.0],
            },
        )
        .expect("the hero is created");
    // 80 xp is level 2, 270 level 3, 650 level 4; (4L+3)/5 for L = 4 is 3.
    world.action(
        "ScriptActionGiveAvatarXP",
        &[Arg::str("pl_Human"), Arg::Int(650)],
    );
    let avatar = world.world().avatar_xp("pl_Human").expect("a record");
    assert_eq!(avatar.xp, 650);
    assert_eq!(avatar.level, 4);
    assert_eq!(avatar.skill_points, 3, "one point per level");
    let hero_level = world.world().entity(hero).map(|e| e.level);
    assert_eq!(hero_level, Some(3), "the hero rose to (4 x 4 + 3) / 5");
    // The same grant again is clamped: the table's last row is 430,000,000 and a grant is cut to
    // `lastXP - currentXP - 1`.
    world.action(
        "ScriptActionGiveAvatarXP",
        &[Arg::str("pl_Human"), Arg::Int(i32::MAX)],
    );
    let clamped = world.world().avatar_xp("pl_Human").expect("a record");
    assert!(clamped.xp < world.world().xp_table().last_xp());
    // The cut keeps the grant below the last row, so the last level needs xp that already equals
    // the row (a save or another write): the loop stops one level short here.
    assert_eq!(clamped.level, world.world().xp_table().len() as u16 - 1);
    // An unknown player and a zero grant change nothing.
    world.action(
        "ScriptActionGiveAvatarXP",
        &[Arg::str("pl_NoSuchPlayer"), Arg::Int(100)],
    );
    world.action(
        "CScriptActionGiveAvatarXP",
        &[Arg::str("pl_Human"), Arg::Int(0)],
    );
    assert!(world.world().avatar_xp("pl_NoSuchPlayer").is_none());
    assert!(!world.unmodelled().keys().any(|k| k.contains("AvatarXP")));
}

/// The walk, attack, hold and look-at classes of the first deliverable: the world receives the
/// command the engine would issue, and the mode, the hold flag and the facing request are kept
/// (`SF2-SCRIPT-CMD-FIGURERUNTOENTITY`, `-ATTACK`, `-HOLDPOSITION`, `-FIGURELOOKATDIRECTION`).
#[test]
fn walk_attack_hold_and_look_at_reach_the_world() {
    let Some(gold) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut world = gold.game_world();
    let figures: Vec<(String, sf2_game::EntityId)> = world
        .world()
        .entities()
        .iter()
        .filter(|e| e.class == EntityClass::Figure && e.alive && e.tag.is_some())
        .map(|e| (e.tag.clone().unwrap(), e.id))
        .collect();
    assert!(figures.len() >= 2, "two tagged figures");
    let (walker, _) = figures[0].clone();
    let (target, _) = figures[1].clone();

    // `FigureRunToEntity{Tag, TargetTag}`: (Tag, TargetTag, Continuous 3, Run 1, CutsceneWalk 0).
    world.action(
        "CScriptActionCommandGoto",
        &[
            Arg::str(&walker),
            Arg::str(&target),
            Arg::Int(3),
            Arg::Int(1),
            Arg::Int(0),
        ],
    );
    let order = world.walk_orders().last().cloned().expect("an order");
    assert_eq!((order.mode, order.run, order.cutscene), (3, true, false));
    assert_eq!(order.target, WalkTarget::Tag(target.clone()));
    assert!(world.world().queued_commands() >= 1, "a Goto was queued");
    let mut main = ScriptMain::new(1);
    world.step(&mut main);
    assert!(
        world.world().applied_commands() >= 1,
        "the world applied it"
    );

    // `FigurePatrolWalk{Tag, X, Y}`: the point form (Tag, Patrol 5, Walk 0, X, Y, CutsceneWalk 0).
    world.action(
        "CScriptActionCommandGoto",
        &[
            Arg::str(&walker),
            Arg::Int(5),
            Arg::Int(0),
            Arg::Int(300),
            Arg::Int(300),
            Arg::Int(0),
        ],
    );
    let order = world.walk_orders().last().cloned().expect("an order");
    assert_eq!((order.mode, order.run), (5, false));
    assert_eq!(order.target, WalkTarget::Point([300.0, 300.0]));

    // `FigureAttackEntity{Tag, TargetTag}`: one attack order for the walker's tag.
    let before = world.world().queued_commands();
    world.action(
        "CScriptActionAttack",
        &[Arg::str(&walker), Arg::str(&target), Arg::Int(0)],
    );
    assert_eq!(world.world().queued_commands(), before + 1);

    // `FigureHoldPosition{Tag}`: the figure is stopped and the tag is kept as holding.
    world.action("CScriptActionHoldPosition", &[Arg::str(&walker)]);
    assert!(world.holding().contains(&walker), "the tag holds");

    // `FigureLookAtDirection{Tag, Direction}` is kept as the direction in radians;
    // `FigureLookAtEntity{Tag, TargetTag}` as the target.
    world.action(
        "CScriptActionFigureLookAt",
        &[Arg::str(&walker), Arg::Num(std::f64::consts::FRAC_PI_2)],
    );
    assert!(matches!(
        world.look_at().get(&walker),
        Some(LookAt::Direction(d)) if (*d - std::f32::consts::FRAC_PI_2).abs() < 1e-6
    ));
    world.action(
        "CScriptActionFigureLookAt",
        &[Arg::str(&walker), Arg::str(&target)],
    );
    assert_eq!(
        world.look_at().get(&walker),
        Some(&LookAt::Entity(target.clone()))
    );
    for class in [
        "CScriptActionCommandGoto",
        "CScriptActionAttack",
        "CScriptActionHoldPosition",
        "CScriptActionFigureLookAt",
    ] {
        assert!(
            !world.unmodelled().keys().any(|key| key.ends_with(class)),
            "{class} is modelled"
        );
    }
}

/// The cutscene, speech, choice, ability and range classes of the second batch: the lines and
/// choices are recorded for the UI, the abilities are recorded per tag, and the range conditions
/// answer from the world's own positions, owners and teams (`SF2-SCRIPT-CMD-CUTSCENEBEGIN`,
/// `-CUTSCENEOUTCRY`, `-CHOICE`, `-ENTITYABILITY`, `-SCRIPTTAGINRECTRANGE`, `-PLAYERINCIRCLE`).
#[test]
fn cutscenes_choices_abilities_and_ranges_are_recorded_and_answered() {
    let Some(gold) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut world = gold.game_world();

    // Cutscene: `CutsceneBegin{MusicFile}` ... `CutsceneEnd{}`.
    world.action(
        "CScriptActionCutSceneBegin",
        &[Arg::str(
            "base/sound/00_music/cutscene_music/SPYGLASS_01.mp3",
        )],
    );
    assert_eq!(
        world
            .world()
            .cutscenes()
            .active()
            .map(|run| run.music.as_str()),
        Some("base/sound/00_music/cutscene_music/SPYGLASS_01.mp3")
    );
    // `FigureOutcry{TextTag, Tag}` and the alert form with its resolved text and tail.
    world.action(
        "CScriptActionCutSceneOutCry",
        &[
            Arg::str("P301_CRY_01MEETINGBOR_T001_BOR"),
            Arg::str("Bor"),
            Arg::str("Und, wie erging es dir in der großen, weiten Welt?"),
            Arg::Int(2147483647),
        ],
    );
    // `CutsceneSay{TextTag, Tag}` through the typed hook (the ctor's 3 strings and the tail).
    world.cutscene_say("P300_DLG_KARA_001", "Kara", "Ich bin Kara.", 99);
    // `CScriptActionSay(tag, textTag, text, take)`, the dialog scripts' line.
    world.action(
        "CScriptActionSay",
        &[
            Arg::str("Kara"),
            Arg::str("P300_DLG_KARA_002"),
            Arg::str("Noch einmal vielen Dank!"),
            Arg::Int(101),
        ],
    );
    // `CScriptActionChoice(textTag, text, number)` then `ShowChoices`.
    world.action(
        "CScriptActionChoice",
        &[
            Arg::str("P300_DLG_KARA_004PC"),
            Arg::str("Er wäre sicherlich eine gute Abschreckung ..."),
            Arg::Int(1),
        ],
    );
    world.action("CScriptActionShowChoices", &[]);
    let lines = world.world().cutscenes().lines();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0].text_tag, "P301_CRY_01MEETINGBOR_T001_BOR");
    assert_eq!(lines[0].speaker, "Bor");
    assert!(lines[0].text.starts_with("Und, wie erging es dir"));
    assert_eq!(
        lines[2].text_tag, "P300_DLG_KARA_002",
        "the say keeps its tag"
    );
    let choices = world.world().cutscenes().choices();
    assert_eq!(choices.len(), 1);
    assert_eq!(choices[0].number, 1);
    assert_eq!(world.world().cutscenes().shows(), 1);
    world.action("CScriptActionCutSceneEnd", &[]);
    assert!(world.world().cutscenes().active().is_none());

    // Abilities: `FigureAbilityAdd{Tag, AbilityId}` and the remove form, per tag.
    world.action(
        "CScriptActionEntityAbilityAdd",
        &[Arg::str("Pala1"), Arg::Int(94)],
    );
    assert_eq!(
        world
            .world()
            .abilities()
            .of("Pala1")
            .map(|set| set.iter().copied().collect::<Vec<_>>()),
        Some(vec![94])
    );
    world.action(
        "CScriptActionEntityAbilityRemove",
        &[Arg::str("Pala1"), Arg::Int(94)],
    );
    assert!(world
        .world()
        .abilities()
        .of("Pala1")
        .is_some_and(|s| s.is_empty()));

    // Ranges: a placed figure's own position answers the rectangle, the player's circle and the
    // team's circle (`SF2-SCRIPT-CMD-SCRIPTTAGINRECTRANGE`, `-PLAYERINCIRCLE`, `-TEAMINCIRCLE`).
    let placed = world
        .world()
        .entities()
        .iter()
        .find(|e| e.class == EntityClass::Figure && e.alive && e.tag.is_some() && e.owner.is_some())
        .cloned()
        .expect("an owned, tagged figure");
    let tag = placed.tag.clone().unwrap();
    let (x, y) = (placed.position[0], placed.position[2]);
    let rect = |world: &mut GameWorld, a: f32, b: f32, c: f32, d: f32| {
        world.condition(
            "CScriptConditionScriptTagInRectRange",
            &[
                Arg::str(&tag),
                Arg::Num(f64::from(a)),
                Arg::Num(f64::from(b)),
                Arg::Num(f64::from(c)),
                Arg::Num(f64::from(d)),
            ],
        )
    };
    assert!(
        rect(&mut world, x - 1.0, y - 1.0, x + 1.0, y + 1.0),
        "inside"
    );
    // The corners are normalised, so the reversed order answers the same rectangle
    // (`src: 0x00A10650 [decomp]`).
    assert!(
        rect(&mut world, x + 1.0, y + 1.0, x - 1.0, y - 1.0),
        "normalised"
    );
    assert!(
        !rect(&mut world, x + 10.0, y + 10.0, x + 20.0, y + 20.0),
        "outside"
    );
    // All four edges are inside (`src: 0x00A0F2D0 [decomp]`: only `x > Right` fails). The former
    // "the right and bottom edges are open" assertion protected a misread and is retired.
    assert!(rect(&mut world, x - 1.0, y - 1.0, x, y), "right and bottom");
    assert!(rect(&mut world, x, y, x + 1.0, y + 1.0), "left and top");
    // `AnyFigureIsInRange{Range, X, Y}` (`src: 0x00A0EF70 [decomp]`): any figure in the circle.
    assert!(world.condition(
        "CScriptConditionAnyFigureInCircleRange",
        &[Arg::Int(2), Arg::Num(f64::from(x)), Arg::Num(f64::from(y))],
    ));
    assert!(!world.condition(
        "CScriptConditionAnyFigureInCircleRange",
        &[
            Arg::Int(2),
            Arg::Num(f64::from(x + 500.0)),
            Arg::Num(f64::from(y))
        ],
    ));

    let owner = placed.owner.clone().unwrap();
    assert!(world.condition(
        "CScriptConditionPlayerInCircleRange",
        &[
            Arg::str(&owner),
            Arg::Int(2),
            Arg::Num(f64::from(x)),
            Arg::Num(f64::from(y)),
            Arg::Int(0),
        ],
    ));
    assert!(!world.condition(
        "CScriptConditionPlayerInCircleRange",
        &[
            Arg::str("pl_NoSuchPlayer"),
            Arg::Int(2),
            Arg::Num(f64::from(x)),
            Arg::Num(f64::from(y)),
            Arg::Int(0),
        ],
    ));
    let team_kind = placed.team.expect("a team byte");
    let team = world
        .world()
        .teams()
        .iter()
        .find(|entry| entry.kind == team_kind)
        .map(|entry| entry.name.clone())
        .expect("the team's name");
    assert!(world.condition(
        "CScriptConditionTeamInCircleRange",
        &[
            Arg::str(&team),
            Arg::Int(2),
            Arg::Num(f64::from(x)),
            Arg::Num(f64::from(y)),
            Arg::Int(0),
        ],
    ));
    // `PlayerBuildingIsInRange`: a building the player owns answers around its own position.
    let building = world
        .world()
        .entities()
        .iter()
        .find(|e| e.class == EntityClass::Building && e.alive && e.owner.is_some())
        .cloned()
        .expect("an owned building");
    let (bx, by) = (building.position[0], building.position[2]);
    assert!(world.condition(
        "CScriptConditionPlayerBuildingInCircleRange",
        &[
            Arg::str(building.owner.as_deref().unwrap()),
            Arg::Int(if building.rts { 2 } else { 1 }),
            Arg::Int(i32::try_from(building.kind).unwrap()),
            Arg::Int(3),
            Arg::Num(f64::from(bx)),
            Arg::Num(f64::from(by)),
        ],
    ));
    for class in [
        "CScriptActionCutSceneBegin",
        "CScriptActionCutSceneEnd",
        "CScriptActionCutSceneOutCry",
        "CScriptActionSay",
        "CScriptActionChoice",
        "CScriptActionShowChoices",
        "CScriptActionEntityAbilityAdd",
        "CScriptActionEntityAbilityRemove",
        "CScriptConditionScriptTagInRectRange",
        "CScriptConditionPlayerInCircleRange",
        "CScriptConditionTeamInCircleRange",
        "CScriptConditionPlayerBuildingInCircleRange",
    ] {
        assert!(
            !world.unmodelled().keys().any(|key| key.ends_with(class)),
            "{class} is modelled"
        );
    }
}

/// The classes the P301 intro asks for: teleport, team and player transfer, combat off, the
/// cutscene staging requests and `FigureIsInCombat` (`SF2-SCRIPT-CMD-FIGURETELEPORT`,
/// `-FIGURETEAMTRANSFER`, `-COMBATOFF`, `-STAGING`, `-FIGUREISFIGHTING`).
#[test]
fn the_cutscene_classes_act_on_the_world() {
    let Some(gold) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut world = gold.game_world();
    let figure = world
        .world()
        .entities()
        .iter()
        .find(|e| e.class == EntityClass::Figure && e.alive && e.tag.is_some() && e.team.is_some())
        .cloned()
        .expect("a tagged figure of a team");
    let tag = figure.tag.clone().unwrap();
    world.action(
        "CScriptActionFigureTeleport",
        &[
            Arg::str(&tag),
            Arg::Num(120.5),
            Arg::Num(130.25),
            Arg::Int(1),
        ],
    );
    let at = world.world().entity(figure.id).unwrap().position;
    assert_eq!((at[0], at[2]), (120.5, 130.25));

    let other = world
        .world()
        .teams()
        .iter()
        .find(|t| t.kind != 0 && Some(t.kind) != figure.team)
        .map(|t| (t.name.clone(), t.kind))
        .expect("another team");
    world.action(
        "CScriptActionFigureChangeTeam",
        &[Arg::str(&tag), Arg::str(&other.0)],
    );
    assert_eq!(world.world().entity(figure.id).unwrap().team, Some(other.1));
    world.action(
        "CScriptActionFigureChangePlayer",
        &[Arg::str(&tag), Arg::str("pl_Human")],
    );
    assert_eq!(
        world.world().entity(figure.id).unwrap().owner.as_deref(),
        Some("pl_Human")
    );

    assert!(!world.world().combat_off());
    world.action("CScriptActionCombatTurnOffAll", &[Arg::Int(1)]);
    assert!(world.world().combat_off());
    world.action("CScriptActionCombatTurnOffAll", &[Arg::Int(0)]);
    assert!(!world.world().combat_off());
    assert!(!world.condition("CScriptConditionScriptTagIsFighting", &[Arg::str(&tag)]));

    world.action(
        "CScriptActionFigureHideWeapons",
        &[Arg::str(&tag), Arg::Int(1)],
    );
    world.action("CScriptActionFigureJobTalk", &[Arg::str(&tag)]);
    world.action(
        "CScriptActionFigureRenderOnly",
        &[Arg::str("pl_HumanAvatar"), Arg::str(&tag)],
    );
    world.action(
        "CScriptActionAddCameraTake",
        &[
            Arg::str("CS_A_01_Take06"),
            Arg::str("default"),
            Arg::str("default"),
        ],
    );
    world.action("CScriptActionCameraTrackBegin", &[]);
    let staging = world.staging().clone();
    assert!(staging.weapons_hidden.contains(&tag) && staging.talking.contains(&tag));
    assert_eq!(
        staging.render_only,
        ["pl_HumanAvatar".to_string(), tag.clone()]
    );
    assert_eq!(staging.camera.takes().len(), 1);
    assert!(staging.camera.playing());
    world.action("CScriptActionCameraTrackEnd", &[]);
    world.action("CScriptActionFigureRenderOnlyUnhide", &[]);
    world.action("CScriptActionFigureStopJob", &[Arg::str(&tag)]);
    world.action(
        "CScriptActionFigureHideWeapons",
        &[Arg::str(&tag), Arg::Int(0)],
    );
    assert_eq!(*world.staging(), sf2_script::Staging::default());
    assert!(world.unmodelled().is_empty(), "{:?}", world.unmodelled());
}

/// A living figure of the p300 world with the asked properties: its unit id, tag, unit type and
/// owner.
fn a_living_figure(
    world: &sf2_game::World,
    only: Option<&str>,
) -> Option<(u32, String, i32, Option<String>)> {
    world.entities().iter().find_map(|entity| {
        let unit = entity.unit?;
        let tag = entity.tag.clone()?;
        if !entity.alive
            || entity.class != EntityClass::Figure
            || only.is_some_and(|name| entity.owner.as_deref() != Some(name))
        {
            return None;
        }
        Some((
            unit.id,
            tag,
            i32::try_from(unit.category).ok()?,
            entity.owner.clone(),
        ))
    })
}

/// `PlayerBuildingTeamTransfer` kills the player's non-avatar figures and gives its buildings the
/// team (`CScriptActionPlayerVanishRTSUnitsAndBuildingChangeTeam`, `src: 0x008657F0 [decomp]`).
#[test]
fn player_vanish_rts_kills_the_units_and_moves_the_buildings() {
    let Some(gold) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut world = gold.game_world();
    // A player that owns both a figure and a building on this map.
    let owner = world
        .world()
        .players()
        .iter()
        .map(|row| row.name.clone())
        .find(|name| {
            let owned = |class| {
                world
                    .world()
                    .entities()
                    .iter()
                    .any(|e| e.alive && e.class == class && e.owner.as_deref() == Some(name))
            };
            owned(EntityClass::Figure) && owned(EntityClass::Building)
        });
    let Some(owner) = owner else {
        eprintln!("skip: p300 has no player with a figure and a building");
        return;
    };
    let team = world
        .world()
        .teams()
        .iter()
        .find(|team| world.world().player_team(&owner) != Some(team.kind))
        .map(|team| (team.name.clone(), team.kind));
    let Some((team_name, team_kind)) = team else {
        eprintln!("skip: p300 has no second team");
        return;
    };
    let figures: Vec<_> = world
        .world()
        .entities()
        .iter()
        .filter(|entity| {
            entity.alive
                && entity.class == EntityClass::Figure
                && entity.owner.as_deref() == Some(owner.as_str())
                && entity.unit.map(|unit| unit.category) != Some(4)
        })
        .map(|entity| entity.id)
        .collect();
    let buildings: Vec<_> = world
        .world()
        .entities()
        .iter()
        .filter(|entity| {
            entity.alive
                && entity.class == EntityClass::Building
                && entity.owner.as_deref() == Some(owner.as_str())
        })
        .map(|entity| entity.id)
        .collect();
    assert!(!figures.is_empty() && !buildings.is_empty());
    world.action(
        "CScriptActionPlayerVanishRTSUnitsAndBuildingChangeTeam",
        &[Arg::str(&owner), Arg::str(&team_name)],
    );
    for id in figures {
        assert!(!world.world().entity(id).unwrap().alive, "{id:?}");
    }
    for id in buildings {
        assert_eq!(world.world().entity(id).unwrap().team, Some(team_kind));
    }
}

/// `PlayerHasGood`, `PlayerUnitExists`, `WorkerHaveJob` and `BuildingIsAboutToBeBuilt` read the
/// world's stock, its unit ids, its workers and its construction sites (`SF2-SCRIPT-CMD-PLAYERHASGOOD`,
/// `-CMD-PLAYERUNITEXISTS`, `-CMD-WORKERJOB`, `SF2-UI` "BuildingIsAboutToBeBuilt").
#[test]
fn the_goods_unit_worker_and_site_conditions_read_the_world() {
    let Some(gold) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut world = gold.game_world();

    // A unit id of a living figure of a player the map has; that player's stock and units are the
    // ones the conditions read.
    let Some((unit, _, _, Some(player))) = a_living_figure(world.world(), None) else {
        eprintln!("skip: p300 has no owned figure");
        return;
    };
    assert!(world.world().has_player(&player));

    // PlayerHasGood: silver (kind 4) is a goods stock the script's own commands write.
    world
        .world_mut()
        .inventory_mut()
        .transfer_good(&player, 4, 50);
    let mut has_good = |amount: i32| {
        world.condition(
            "CScriptConditionPlayerHasGood",
            &[Arg::str(&player), Arg::Int(4), Arg::Int(amount)],
        )
    };
    assert!(has_good(50));
    assert!(!has_good(51));

    let count = world.world().unit_amount(&player, unit);
    assert!(count > 0);
    let mut amount = |id: u32, n: i32| {
        world.condition(
            "CScriptConditionPlayerUnitExists",
            &[
                Arg::str(&player),
                Arg::Int(i32::try_from(id).unwrap()),
                Arg::Int(n),
            ],
        )
    };
    assert!(amount(unit, i32::try_from(count).unwrap()));
    assert!(!amount(unit, i32::try_from(count + 1).unwrap()));

    // WorkerHaveJob: the economy is off on a campaign map, so no worker gathers.
    assert!(!world.condition("CScriptConditionWorkerHaveJob", &[Arg::Int(1), Arg::Int(1)]));

    // BuildingIsAboutToBeBuilt: no construction site of that id exists yet.
    assert!(!world.condition(
        "CScriptConditionTutorialGetBuildHouseMouseToolActive",
        &[Arg::Int(128)],
    ));
}

/// `FigureKill` takes the tag's figures out, `FigureChangeUnit` swaps a figure's unit in place,
/// `ActivateClan` marks the player's clan, and the tech tree and the game-over report land in the
/// world (`SF2-SCRIPT-CMD-FIGUREKILL`, `-CMD-FIGURECHANGEUNIT`, `-CMD-ACTIVATECLAN`,
/// `-CMD-PLAYERADDBUILDING`, `-CMD-PLAYERGAMEOVER`).
#[test]
fn figure_life_the_tech_tree_and_the_game_over_act_on_the_world() {
    let Some(gold) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut world = gold.game_world();

    // FigureKill on a real tag.
    let Some((_, tag, _, _)) = a_living_figure(world.world(), None) else {
        eprintln!("skip: p300 has no tagged figure");
        return;
    };
    let victims: Vec<_> = world
        .world()
        .living_tagged(&tag)
        .filter(|entity| entity.class == EntityClass::Figure)
        .map(|entity| entity.id)
        .collect();
    assert!(!victims.is_empty());
    world.action("CScriptActionFigureKill", &[Arg::str(&tag)]);
    for id in victims {
        assert!(
            !world.world().entity(id).unwrap().alive,
            "the hit is lethal"
        );
    }

    // FigureChangeUnit: another figure becomes a record of its own table, same entity id.
    let Some((old_unit, tag, category, _)) = a_living_figure(world.world(), None) else {
        eprintln!("skip: p300 has no second figure");
        return;
    };
    let target = gold
        .stack
        .iter_chunk(if category == 2 { 9006 } else { 9005 })
        .find_map(|resolved| sf2_data::UnitBase::of(resolved.record)?.id())
        .filter(|id| *id != old_unit)
        .unwrap_or(old_unit);
    let id = world
        .world()
        .living_tagged(&tag)
        .next()
        .map(|entity| entity.id)
        .expect("the figure");
    world.action(
        "CScriptActionFigureChangeUnit",
        &[
            Arg::str(&tag),
            Arg::Int(i32::try_from(target).unwrap()),
            Arg::Int(1),
        ],
    );
    let changed = world.world().entity(id).expect("the same entity");
    assert_eq!(changed.id, id);
    assert_eq!(changed.unit.map(|unit| unit.id), Some(target));
    assert_eq!(changed.tag.as_deref(), Some(tag.as_str()));

    // ActivateClan, the two tech-tree adders and the game-over report.
    let player = sf2_game::DEFAULT_PLAYER;
    world.action("CScriptActionActivateClan", &[Arg::str(player)]);
    assert_eq!(
        world
            .world()
            .clan_state(player)
            .map(sf2_game::ClanState::state),
        Some(sf2_game::ActivationState::Active)
    );
    world.action(
        "CScriptActionPlayerAddBuilding",
        &[Arg::str(player), Arg::Int(128)],
    );
    world.action(
        "CScriptActionPlayerAddBuildingUpgrade",
        &[Arg::str(player), Arg::Int(10)],
    );
    assert!(world.world().tech().has_building(player, 128));
    assert!(world.world().tech().has_upgrade(player, 10));
    world.action(
        "CScriptActionPlayerGameOver",
        &[Arg::str(player), Arg::str(""), Arg::str("")],
    );
    assert!(world.world().script_flags().player_out(player));
    assert_eq!(world.staging().game_over.len(), 1);
}

/// The AI clan actions of `GdsActionsAi.lua` write the world's clan state (`SF2-SCRIPT-CMD-AIACTIONS`,
/// `SF2-AI-CLAN`): activation, the five named parameters and the generic one, the enemy list and the
/// tech allow list; a name the map has no player for changes nothing.
#[test]
fn the_ai_actions_write_the_clans_state() {
    let Some(gold) = gold_with_prefix("p301") else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set or has no p301");
        return;
    };
    let mut world = GameWorld::new(gold.world());
    let player = world
        .world()
        .players()
        .iter()
        .map(|row| row.name.clone())
        .find(|name| name != "pl_Human")
        .unwrap_or_else(|| "pl_Human".to_string());
    world.action("CScriptActionActivateClan", &[Arg::str(&player)]);
    let clan = world.world().clan_state(&player).expect("the clan").clone();
    assert_eq!(clan.state(), sf2_game::ActivationState::Active);
    assert_eq!(clan.activation_clock, Some(world.world().tick()));

    let steps: [(&str, u32, sf2_data::ai::ClanParameter); 5] = [
        (
            "CScriptActionAiSetClanParameterAttackFrequency",
            3,
            sf2_data::ai::ClanParameter::AttackFrequency,
        ),
        (
            "CScriptActionAiSetClanParameterTroupsize",
            20,
            sf2_data::ai::ClanParameter::TroupSize,
        ),
        (
            "CScriptActionAiSetClanParameterMilitaryOffensive",
            30,
            sf2_data::ai::ClanParameter::MilitaryOffensivePercent,
        ),
        (
            "CScriptActionAiSetClanParameterConstructionOffensive",
            51,
            sf2_data::ai::ClanParameter::ConstructionOffensivePercent,
        ),
        (
            "CScriptActionAiSetClanParameterLevel",
            4,
            sf2_data::ai::ClanParameter::Level,
        ),
    ];
    for (class, value, parameter) in steps {
        world.action(
            class,
            &[Arg::str(&player), Arg::Int(i32::try_from(value).unwrap())],
        );
        assert_eq!(
            world
                .world()
                .clan_state(&player)
                .map(|clan| clan.params.parameter(parameter)),
            Some(value),
            "{class}"
        );
    }
    // AIUnitTimerSet passes Type = 6 in front of the value, so parameter 6 moves.
    world.action(
        "CScriptActionAiSetClanParameterGeneric",
        &[Arg::str(&player), Arg::Int(6), Arg::Int(15)],
    );
    assert_eq!(
        world.world().clan_state(&player).map(|clan| clan
            .params
            .parameter(sf2_data::ai::ClanParameter::UnitTimerSeconds)),
        Some(15)
    );

    // The three enemy actions, in tag order.
    for tag in ["Yria", "Boris"] {
        world.action(
            "CScriptActionAiAddEnemy",
            &[Arg::str(&player), Arg::str(tag)],
        );
    }
    let tags: Vec<String> = world
        .world()
        .clan_state(&player)
        .map(|clan| clan.enemies.tags().map(str::to_string).collect())
        .unwrap_or_default();
    assert_eq!(tags, vec!["Boris".to_string(), "Yria".to_string()]);
    world.action(
        "CScriptActionAiRemoveEnemy",
        &[Arg::str(&player), Arg::str("Yria")],
    );
    assert!(world
        .world()
        .clan_state(&player)
        .is_some_and(|clan| clan.enemies.contains("Boris") && !clan.enemies.contains("Yria")));
    world.action("CScriptActionAiClearEnemyList", &[Arg::str(&player)]);
    assert!(world
        .world()
        .clan_state(&player)
        .is_some_and(|clan| clan.enemies.is_empty()));

    // The two tech actions: the constant says building (0) or upgrade (1).
    world.action("CScriptActionAiFullTechtree", &[Arg::str(&player)]);
    assert!(world
        .world()
        .clan_state(&player)
        .is_some_and(|clan| clan.tech.all()));
    world.action(
        "CScriptActionAiAddToTechtree",
        &[Arg::str(&player), Arg::Int(128), Arg::Int(0)],
    );
    world.action(
        "CScriptActionAiAddToTechtree",
        &[Arg::str(&player), Arg::Int(10), Arg::Int(1)],
    );
    let clan = world.world().clan_state(&player).expect("the clan");
    assert!(clan.tech.building_allowed(128) && clan.tech.upgrade_allowed(10));

    // AIPlayerDeactivate stops the clan; a name with no player behind it changes nothing.
    world.action("CScriptActionAiDeActivateClan", &[Arg::str(&player)]);
    assert_eq!(
        world
            .world()
            .clan_state(&player)
            .map(sf2_game::ClanState::state),
        Some(sf2_game::ActivationState::Deactivated)
    );
    world.action("CScriptActionAiDeActivateClan", &[Arg::str("NoSuchPlayer")]);
    assert!(world.world().clan_state("NoSuchPlayer").is_none());
}

/// `UnitInCircleRange` finds a unit by type and id inside the circle, `AvatarIsFemale` reads the
/// sex word, and the effects, sounds and camera requests land in the staging record
/// (`SF2-SCRIPT-CMD-UNITCHANGERANGE`, `-CMD-AVATARISFEMALE`, `-CMD-STAGING`).
#[test]
fn unit_range_avatar_sex_effects_sounds_and_camera_are_answered() {
    let Some(gold) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut world = gold.game_world();

    let Some((unit, _, category, _)) = a_living_figure(world.world(), None) else {
        eprintln!("skip: p300 has no figure");
        return;
    };
    let at = world
        .world()
        .entities()
        .iter()
        .find(|entity| entity.alive && entity.unit.map(|u| u.id) == Some(unit))
        .map(|entity| [entity.position[0], entity.position[2]])
        .expect("the figure");
    let mut in_circle = |x: f32, y: f32| {
        world.condition(
            "CScriptConditionUnitInCircleRange",
            &[
                Arg::Int(category),
                Arg::Int(i32::try_from(unit).unwrap()),
                Arg::Num(1.0),
                Arg::Num(f64::from(x)),
                Arg::Num(f64::from(y)),
            ],
        )
    };
    assert!(in_circle(at[0], at[1]));
    assert!(!in_circle(at[0] + 500.0, at[1] + 500.0));

    // AvatarIsFemale: male until the word is set.
    let player = sf2_game::DEFAULT_PLAYER;
    assert!(!world.condition("CScriptConditionAvatarIsFemale", &[Arg::str(player)]));
    world
        .world_mut()
        .script_flags_mut()
        .set_avatar_female(player, true);
    assert!(world.condition("CScriptConditionAvatarIsFemale", &[Arg::str(player)]));

    // Effects, sounds and the camera.
    world.action(
        "CScriptActionStartEffect",
        &[
            Arg::str("Fire"),
            Arg::str("base/gfx/effects/Effect_Fire_01"),
            Arg::Int(0),
        ],
    );
    world.action("CScriptActionStopEffect", &[Arg::str("Fire")]);
    world.action(
        "CScriptActionStartSound",
        &[Arg::str("09_combat/steel1"), Arg::Int(1)],
    );
    world.action(
        "CScriptActionStartSound",
        &[
            Arg::str("09_combat/steel2"),
            Arg::Int(10),
            Arg::Int(20),
            Arg::Int(30),
            Arg::Int(50),
            Arg::Int(10),
            Arg::Int(0),
        ],
    );
    let staging = world.staging();
    assert_eq!(staging.effects.len(), 2);
    assert!(staging.effects[0].start && !staging.effects[1].start);
    assert_eq!(staging.sounds.len(), 2);
    assert!(staging.sounds[0].looped);
    assert_eq!(staging.sounds[1].position, Some([10.0, 20.0, 30.0]));
    assert_eq!(staging.sounds[1].falloff, Some((50.0, 10.0)));
    assert!(!staging.sounds[1].looped);
    world.camera(Camera::Play, "CScriptActionCameraTrackBegin", &[]);
    assert!(world.staging().camera.playing());
    // `CameraStop` is the still camera's own event; the take track keeps playing (`SF2-CUT-END`).
    world.action(
        "CScriptActionSetStillCamera",
        &[10.0f64, 20.0, 30.0, 40.0, 50.0, 60.0].map(Arg::Num),
    );
    assert_eq!(
        world.staging().camera.still().map(|still| still.look_at),
        Some([40.0, 50.0, 60.0])
    );
    world.action("CScriptActionStopStillCamera", &[]);
    assert!(world.staging().camera.still().is_none());
    assert!(world.staging().camera.playing());
    // `SetCamera` is the tutorial camera; `CameraTakePlay` sets one take immediately
    // (`SF2-CUT-TUTORIALCAM`, `SF2-CUT-TRACK`).
    world.action(
        "CScriptActionSetCamera",
        &[Arg::str("pl_HumanAvatar"), Arg::Num(2.0)],
    );
    let tutorial = world
        .staging()
        .tutorial_camera
        .clone()
        .expect("the tutorial camera request");
    assert_eq!(tutorial.center, "pl_HumanAvatar");
    assert_eq!(tutorial.value, 2.0);
    world.action(
        "CScriptActionSetCurrentTake",
        &[Arg::str(
            "base/script/dialogcameratakes/gameover_camera.tak",
        )],
    );
    assert_eq!(
        world
            .staging()
            .camera
            .current()
            .map(|take| take.name.as_str()),
        Some("base/script/dialogcameratakes/gameover_camera.tak")
    );

    // None of these went to the unmodelled count.
    for class in [
        "CScriptConditionUnitInCircleRange",
        "CScriptConditionAvatarIsFemale",
        "CScriptActionStartEffect",
        "CScriptActionStopEffect",
        "CScriptActionStartSound",
        "CScriptActionStopStillCamera",
        "CScriptActionCameraTrackBegin",
        "CScriptActionSetStillCamera",
        "CScriptActionSetCamera",
        "CScriptActionSetCurrentTake",
    ] {
        assert!(
            !world.unmodelled().keys().any(|key| key.ends_with(class)),
            "{class} is modelled"
        );
    }
}

/// The GDS parameter tables complete a file or map name with `sModifyPath` + `sModifyExtension`
/// before the constructor runs (`SF2-SCRIPT-PARAMS`), so the path the world's staging record keeps
/// is the layer-qualified one - `base/gfx/effects/<name>.xml` - not the bare name a script writes.
#[test]
fn effect_and_sound_names_reach_the_world_with_their_layer_path() {
    let Some(gold) = gold_with_prefix("p302") else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set or has no p302");
        return;
    };
    let host = gold.build(0x5F32_0003);
    let mut started = gold.world();
    started.start_campaign(&gold.stack, 26, Some([100.0, 100.0]));
    let mut world = GameWorld::with_stack(started, Rc::clone(&gold.stack));
    let mut main = host.main.borrow_mut();
    world.run(&mut main, 3_000);
    let effects = &world.staging().effects;
    assert!(!effects.is_empty(), "the map starts effects");
    for effect in effects.iter().filter(|effect| effect.start) {
        assert!(
            effect.file.contains("/gfx/effects/") && effect.file.ends_with(".xml"),
            "{}",
            effect.file
        );
    }
    for sound in &world.staging().sounds {
        assert!(
            sound.file.contains("/sound/") && sound.file.contains('.'),
            "{}",
            sound.file
        );
    }
}

/// `PlayerSpellIsMemorized{Player, Hero, Spell}` as P301's tutorial polls it
/// (`SF2-SPELLS-MEM-D-CONDITION`): false while Flash is only in Lya's book, true once it is in
/// her bar.
#[test]
fn p301_the_spell_memorized_condition_reads_the_bar() {
    let Some(gold) = gold_with_prefix("p301") else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set or has no p301");
        return;
    };
    let mut started = gold.world();
    started.load_spells(&gold.stack);
    started.start_campaign(&gold.stack, 26, Some([100.0, 100.0]));
    // This test is the condition's own rule, not the fill switch: a campaign start turns the
    // switch on (owner decision 2026-12-03), so turn it off before Lya's figure exists.
    started.set_fill_bar_from_book(false);
    for hero in [8, 9] {
        started
            .add_hero(&gold.stack, "pl_Human", hero)
            .expect("Bor and Lya");
    }
    started.add_avatar_xp("pl_Human", 400);
    started
        .spawn_hero(&gold.stack, "pl_Human", "HeroLya", [104.0, 100.0])
        .expect("Lya");
    let mut world = GameWorld::with_stack(started, Rc::clone(&gold.stack));
    const CLASS: &str = "CScriptConditionTutorialSpellMemorized";
    let args = [Arg::str("default"), Arg::Int(2), Arg::Int(13)];
    assert!(!world.condition(CLASS, &args));
    world
        .world_mut()
        .memorize("pl_Human", sf2_game::Who::Hero(1), 0, 13)
        .expect("Flash is in the book");
    assert!(world.condition(CLASS, &args));
    assert!(!world.condition(CLASS, &[Arg::str("default"), Arg::Int(0), Arg::Int(13)]));
    assert!(MODELLED_CONDITIONS.contains(&CLASS));
    assert!(!world.unmodelled().keys().any(|key| key.ends_with(CLASS)));
}

// ---------------------------------------------------------------- the tutorial state block

/// The tutorial machine of `tutorial.lua`: the one machine that carries both its first and an
/// early block state.
fn tutorial_machine(main: &ScriptMain) -> Option<&sf2_script::runtime::Machine> {
    main.machines.values().find(|machine| {
        let names: Vec<&str> = machine.states.values().map(|s| s.name.as_str()).collect();
        names.contains(&"TutorialRunning") && names.contains(&"Block2d")
    })
}

/// The name of the tutorial machine's current state.
fn tutorial_state(main: &ScriptMain) -> Option<String> {
    let machine = tutorial_machine(main)?;
    let id = machine.current?;
    machine.states.get(&id).map(|state| state.name.clone())
}

/// What a player's screen answers after a step: hints show and clear themselves; a task is on
/// screen until the script marked it solved, and then the player clicks it away.
fn drive_tutorial_ui(world: &mut World) {
    let queue: Vec<(u32, bool)> = world
        .tutorial()
        .texts()
        .iter()
        .map(|text| (text.take, text.info))
        .collect();
    for (take, info) in queue {
        if info || world.tutorial().is_solved(take) {
            world.set_tutorial_text_on_screen(take, false);
            world.set_tutorial_text_finished(take, true);
        } else {
            world.set_tutorial_text_on_screen(take, true);
        }
    }
}

/// Move a living figure to a point (the test's stand-in for the player walking there).
fn move_to(world: &mut World, tag: &str, at: [f32; 2]) {
    let id = world.living_tagged(tag).next().map(|entity| entity.id);
    if let Some(entity) = id.and_then(|id| world.entity_mut(id)) {
        entity.position[0] = at[0];
        entity.position[2] = at[1];
        entity.ground = None;
        entity.offset = 0.0;
    }
}

/// `SF2-WORLD-TUTORIAL` end to end: P301's own `tutorial.lua` machine walks its Blocks 2-3 on a
/// headless world while the test plays the screen the tutorial asks about (a selected avatar, a
/// task on screen, the camera mode, the portrait button). The first ten minutes must leave no
/// batch-3/4 class unmodelled.
#[test]
fn p301_the_tutorial_machine_advances_through_blocks_2_and_3() {
    use std::collections::BTreeMap;

    let Some(gold) = gold_with_prefix("p301") else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set or has no p301");
        return;
    };
    let host = gold.build(0x5F32_0010);
    let mut started = gold.world();
    started.start_campaign(&gold.stack, 26, Some([150.0, 290.0]));
    let mut world = GameWorld::with_stack(started, Rc::clone(&gold.stack));
    let mut main = host.main.borrow_mut();
    main.record_fires = true;
    // The new-game page's "full tutorial" (`SF2-WORLD-NEWGAME-TUTORIAL`).
    for name in ["mf_P301_Tutorial", "mf_P301_MoreTutorial"] {
        main.set_value("", name, 1, &mut world);
    }
    let avatar = world
        .world()
        .entities_tagged("pl_HumanAvatar")
        .next()
        .map(|entity| entity.id)
        .expect("the campaign start places the avatar");
    let marker = world
        .world()
        .entities_tagged("GotoMarker")
        .next()
        .map(|entity| [entity.position[0], entity.position[2]])
        .expect("p301 carries the GotoMarker");
    world.world_mut().set_tutorial_selection(vec![avatar]);

    // The player follows the prompts; the intro cutscene runs for ~43 s first, and the run is the
    // first ten minutes of P301.
    let mut state = String::new();
    let mut killed = false;
    let mut reached = None;
    for step in 0..6_000u64 {
        world.step(&mut main);
        drive_tutorial_ui(world.world_mut());
        if let Some(name) = tutorial_state(&main) {
            if name != state {
                println!("step {step}: tutorial state {state} -> {name}");
                state = name;
            }
            if state == "Block2d" {
                // Walk onto the marker when the task asks for it (the cutscene teleported the
                // avatar around before).
                move_to(world.world_mut(), "pl_HumanAvatar", marker);
            }
            if state == "Block2b" || state == "Block2c" {
                // The player zooms out of third person again.
                let mode = if state == "Block2b" { 4 } else { 0 };
                world.world_mut().set_tutorial_camera_mode(mode);
            }
            if state == "Block2" {
                // The player right-clicks the avatar portrait; the screen raises its state
                // (`kTutState_AvatarPortraitRMB`, `gdsparamsenums.lua:19`).
                world
                    .world_mut()
                    .set_tutorial_state("kTutState_AvatarPortraitRMB");
            }
            if state == "Block3" {
                // The foe is placed and then killed by the player's blows; the test takes the
                // kill directly so the run does not depend on the combat loop's length.
                move_to(world.world_mut(), "FirstFoe", [180.0, 297.0]);
                if !killed {
                    world.action("CScriptActionFigureKill", &[Arg::str("FirstFoe")]);
                    killed = true;
                }
            }
            if state == "Block4" && reached.is_none() {
                reached = Some(step);
            }
        }
    }
    println!("tutorial state after ten minutes: {state}");
    let unmodelled: BTreeMap<&str, u64> = world
        .unmodelled()
        .iter()
        .map(|(key, count)| (key.as_str(), *count))
        .collect();
    println!("unmodelled after the run: {unmodelled:#?}");
    assert!(
        reached.is_some(),
        "the tutorial machine did not reach Block4 (stuck in {state})"
    );
    for class in [
        "CScriptActionTutorialSay",
        "CScriptActionTutorialSetSolved",
        "CScriptActionSetTutorialState",
        "CScriptActionResetTutorialState",
        "CScriptActionTutorialSetUIMarker",
        "CScriptActionTutorialResetUIMarker",
        "CScriptActionStartVisualTimer",
        "CScriptActionStopVisualTimer",
        "CScriptActionStopSound",
        "CScriptConditionTutorialStateSet",
        "CScriptConditionTutorialIsTextOnScreen",
        "CScriptConditionTutorialIsTextFinished",
        "CScriptConditionTutorialEquipmentDialogVisible",
        "CScriptConditionTutorialQuestbookDialogVisible",
        "CScriptConditionTutorialInventoryPageSelected",
        "CScriptConditionTutorialFigureSelected",
        "CScriptConditionTutorialUnitAmountSelected",
        "CScriptConditionTutorialGroupContainsUnits",
        "CScriptConditionTutorialGetBuildingTypeSelected",
        "CScriptConditionTutorialIsCameraActive",
        "CScriptConditionVisualTimerActive",
    ] {
        assert!(
            !world.unmodelled().keys().any(|key| key.ends_with(class)),
            "{class} was asked but is not modelled"
        );
    }
}

/// The actions and conditions answer from the world's block, not from a stub: each call of
/// batches 3 and 4 writes a field and the matching condition reads it back.
#[test]
fn the_tutorial_classes_write_and_read_the_state_block() {
    let Some(gold) = gold_with_prefix("p301") else {
        return;
    };
    let mut started = gold.world();
    started.start_campaign(&gold.stack, 26, Some([150.0, 290.0]));
    let mut world = GameWorld::new(started);
    let avatar = world
        .world()
        .entities_tagged("pl_HumanAvatar")
        .next()
        .map(|entity| entity.id)
        .expect("the avatar");
    let building = world
        .world()
        .entities()
        .iter()
        .find(|entity| entity.class == EntityClass::Building && entity.rts)
        .map(|entity| (entity.id, entity.kind))
        .expect("an RTS building");

    // State flags.
    world.action(
        "CScriptActionSetTutorialState",
        &[Arg::str("kTutState_FreezeIsoCamZoom")],
    );
    assert!(world.condition(
        "CScriptConditionTutorialStateSet",
        &[Arg::str("kTutState_FreezeIsoCamZoom")]
    ));
    world.action(
        "CScriptActionResetTutorialState",
        &[Arg::str("kTutState_FreezeIsoCamZoom")],
    );
    assert!(!world.condition(
        "CScriptConditionTutorialStateSet",
        &[Arg::str("kTutState_FreezeIsoCamZoom")]
    ));

    // Text, solved, on screen and finished.
    world.action(
        "CScriptActionTutorialSay",
        &[
            Arg::Int(3),
            Arg::str("TUT_P301_TUT_Group_T003_Speaker"),
            Arg::str("Select your avatar"),
            Arg::Int(0),
            Arg::Int(0x00FF_FFFF),
        ],
    );
    assert_eq!(
        world
            .world()
            .tutorial()
            .text(3)
            .map(|text| text.text.as_str()),
        Some("Select your avatar")
    );
    world.world_mut().set_tutorial_text_on_screen(3, true);
    assert!(world.condition("CScriptConditionTutorialIsTextOnScreen", &[Arg::Int(3)]));
    world.action("CScriptActionTutorialSetSolved", &[Arg::Int(3)]);
    assert!(world.world().tutorial().is_solved(3));
    world.world_mut().set_tutorial_text_on_screen(3, false);
    world.world_mut().set_tutorial_text_finished(3, true);
    assert!(!world.condition("CScriptConditionTutorialIsTextOnScreen", &[Arg::Int(3)]));
    assert!(world.condition("CScriptConditionTutorialIsTextFinished", &[Arg::Int(3)]));

    // Marker and visual timer.
    world.action(
        "CScriptActionTutorialSetUIMarker",
        &[
            Arg::Num(10.0),
            Arg::Num(20.0),
            Arg::Num(30.0),
            Arg::Num(40.0),
            Arg::str("marker"),
        ],
    );
    let marker = world
        .world()
        .tutorial()
        .marker()
        .cloned()
        .expect("a marker");
    assert_eq!(
        [marker.left, marker.top, marker.width, marker.height],
        [10.0, 20.0, 30.0, 40.0]
    );
    world.action("CScriptActionTutorialResetUIMarker", &[]);
    assert!(world.world().tutorial().marker().is_none());

    assert!(!world.condition("CScriptConditionVisualTimerActive", &[]));
    world.action("CScriptActionStartVisualTimer", &[Arg::Num(2.0)]);
    assert!(world.condition("CScriptConditionVisualTimerActive", &[]));
    world.action("CScriptActionStopVisualTimer", &[]);
    assert!(!world.condition("CScriptConditionVisualTimerActive", &[]));

    // Sound stop joins the staging list as a stop.
    world.action("CScriptActionStopSound", &[Arg::str("09_combat/steel1")]);
    assert_eq!(
        world
            .staging()
            .sounds
            .last()
            .map(|sound| (sound.file.as_str(), sound.start)),
        Some(("09_combat/steel1", false))
    );

    // The UI half: pages, selection, groups, mouse tool and camera mode.
    world.world_mut().set_tutorial_character_page(Some(2));
    assert!(world.condition(
        "CScriptConditionTutorialEquipmentDialogVisible",
        &[Arg::Int(2)]
    ));
    assert!(!world.condition(
        "CScriptConditionTutorialEquipmentDialogVisible",
        &[Arg::Int(0)]
    ));
    world.world_mut().set_tutorial_questbook_page(Some(1));
    assert!(world.condition(
        "CScriptConditionTutorialQuestbookDialogVisible",
        &[Arg::Int(1)]
    ));
    world.world_mut().set_tutorial_character_selected(Some(2));
    assert!(world.condition(
        "CScriptConditionTutorialInventoryPageSelected",
        &[Arg::Int(2)]
    ));

    world.world_mut().set_tutorial_selection(vec![avatar]);
    assert!(world.condition(
        "CScriptConditionTutorialFigureSelected",
        &[Arg::str("pl_HumanAvatar")]
    ));
    assert!(!world.condition(
        "CScriptConditionTutorialFigureSelected",
        &[Arg::str("no_such_tag")]
    ));
    assert!(!world.condition("CScriptConditionTutorialUnitAmountSelected", &[Arg::Int(1)]));
    world.world_mut().set_tutorial_selection(vec![building.0]);
    assert!(world.condition(
        "CScriptConditionTutorialGetBuildingTypeSelected",
        &[Arg::Int(i32::try_from(building.1).unwrap_or(0))]
    ));

    world.world_mut().set_tutorial_place_building(Some(128));
    assert!(world.condition(
        "CScriptConditionTutorialGetBuildHouseMouseToolActive",
        &[Arg::Int(128)]
    ));
    assert!(!world.condition(
        "CScriptConditionTutorialGetBuildHouseMouseToolActive",
        &[Arg::Int(129)]
    ));

    world.world_mut().set_tutorial_camera_mode(4);
    assert!(world.condition("CScriptConditionTutorialIsCameraActive", &[Arg::Int(4)]));
    assert!(!world.condition("CScriptConditionTutorialIsCameraActive", &[Arg::Int(0)]));

    // A short or malformed argument list answers false and writes nothing (the project's
    // no-guess rule).
    assert!(!world.condition("CScriptConditionTutorialEquipmentDialogVisible", &[]));
    assert!(!world.condition(
        "CScriptConditionTutorialGetBuildingTypeSelected",
        &[Arg::str("not a number")]
    ));
    let texts = world.world().tutorial().texts().len();
    world.action("CScriptActionTutorialSay", &[]);
    assert_eq!(world.world().tutorial().texts().len(), texts);
    world.action("CScriptActionSetTutorialState", &[]);
    world.action("CScriptActionTutorialSetUIMarker", &[]);
    assert!(world.world().tutorial().marker().is_none());
    world.action("CScriptActionStartVisualTimer", &[]);
    assert!(!world.world().visual_timer_active());

    // The block hashes into the world's state.
    let before = world.world().state_hash();
    world.world_mut().set_tutorial_state("kTutState_Test");
    assert_ne!(world.world().state_hash(), before);
}

/// Owner decision 2026-12-03 (`SF2-SPELLS-MEM-E-FILL`): a campaign start fills the spell bar from
/// the book, so P301's mandatory "drag Flash into the memory" step is answered without a drag.
#[test]
fn a_campaign_start_fills_the_spell_bar_from_the_book() {
    let Some(gold) = gold_with_prefix("p301") else {
        return;
    };
    let mut started = gold.world();
    started.load_spells(&gold.stack);
    assert!(
        !started.fills_bar_from_book(),
        "the world's own default stays off"
    );
    started.start_campaign(&gold.stack, 26, Some([100.0, 100.0]));
    assert!(
        started.fills_bar_from_book(),
        "a campaign start turns it on"
    );
    started.add_avatar_xp("pl_Human", 400);
    let bor = started
        .add_hero(&gold.stack, "pl_Human", 8)
        .expect("Bor joins");
    let lya = started
        .add_hero(&gold.stack, "pl_Human", 9)
        .expect("Lya joins");
    assert_eq!((bor, lya), (0, 1), "Bor is party slot 0, Lya slot 1");
    let r75 = started.learn_skill("pl_Human", sf2_game::Who::Hero(lya), 75);
    let r76 = started.learn_skill("pl_Human", sf2_game::Who::Hero(lya), 76);
    assert!(
        matches!(r75, Err(sf2_game::SkillRefusal::Learned))
            && matches!(r76, Err(sf2_game::SkillRefusal::Learned)),
        "her record's automatic skills already teach the Flash line at level 3"
    );
    // The script always spawns a hero's figure after `PlayerHeroAdd` (`FigureHeroSpawn`); the
    // fresh figure's bar is what the switch fills.
    started
        .spawn_hero(&gold.stack, "pl_Human", "HeroLya", [104.0, 100.0])
        .expect("Lya's figure");
    let stores = started
        .spell_stores("pl_Human", sf2_game::Who::Hero(lya))
        .expect("Lya's stores");
    assert!(
        stores.bar.contains(13),
        "Flash is on the bar without a memorize call"
    );
    let mut world = GameWorld::new(started);
    assert!(world.condition(
        "CScriptConditionTutorialSpellMemorized",
        &[Arg::str("default"), Arg::Int(2), Arg::Int(13)]
    ));
}

/// The first living figure's position carrying `tag`, `[x, z]`.
fn figure_position(world: &World, tag: &str) -> Option<[f32; 2]> {
    world
        .living_tagged(tag)
        .next()
        .map(|entity| [entity.position[0], entity.position[2]])
}

/// The batch-5 classes of the p302 script surface (`target\sf2-effort\sf2swmapsR\batches.md`,
/// row 5): every one of them is modelled, and each acts on the world or on the staging record.
///
/// `Teleport2StoredPosition` (`SF2-SCRIPT-CMD-FIGUREBACK`) brings a figure back to the point the
/// last `FigureTeleport` took it from; `FigureFollow` / `TutorialFigureIsFollowing`
/// (`SF2-SCRIPT-CMD-FOLLOW`) keep the followed tag with the walk order;
/// `KillAllRTSUnits` (`SF2-SCRIPT-CMD-KILLALLRTS`) kills the player's chunk-`9006` units in range
/// and leaves the hero beside them; `TeamSetCommonSight` (`SF2-SCRIPT-CMD-COMMONSIGHT`) flags the
/// team; `MinimapAlert` (`SF2-SCRIPT-CMD-MINIMAPALERT`) lands in the staging list;
/// `AtmoZoneChangeType` (`SF2-SCRIPT-CMD-ATMOZONE`) rewrites a zone's day/night sets.
/// `PlayerAddBuilding` and `StopVisualTimer` were already modelled (lanes `sf2figlife` and
/// `sf2tutstate`).
#[test]
fn batch_five_classes_follow_teleport_back_and_the_rest() {
    let Some(gold) = gold_with_prefix("p302") else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set or has no p302");
        return;
    };
    let mut world = gold.game_world();

    // --- FigureFollowEntity / FigureIsFollowing ---------------------------------------------
    let tags: Vec<String> = world
        .world()
        .entities()
        .iter()
        .filter(|entity| entity.alive && entity.class == EntityClass::Figure)
        .filter_map(|entity| entity.tag.clone())
        .collect();
    let (Some(follower), Some(target)) = (tags.first().cloned(), tags.get(1).cloned()) else {
        eprintln!("skip: p302 places no two tagged figures");
        return;
    };
    world.action(
        "CScriptActionFigureFollow",
        &[Arg::str(&follower), Arg::str(&target)],
    );
    assert!(
        world.condition(
            "CScriptConditionTutorialFigureIsFollowing",
            &[Arg::str(&follower), Arg::str(&target)]
        ),
        "{follower} follows {target}"
    );
    assert!(
        !world.condition(
            "CScriptConditionTutorialFigureIsFollowing",
            &[Arg::str(&target), Arg::str(&follower)]
        ),
        "the pair is not symmetric"
    );
    let order = world.walk_orders().last().expect("a follow walk order");
    assert_eq!(
        order.target,
        WalkTarget::Tag(target.clone()),
        "the followed tag stays with the walk order"
    );
    assert_eq!(order.mode, FOLLOW_MODE);
    // A stop replaces the order, as a job replaces a job: the command lands on the next step.
    world.action("CScriptActionFigureStopJob", &[Arg::str(&follower)]);
    world.world_mut().step();
    assert!(
        !world.condition(
            "CScriptConditionTutorialFigureIsFollowing",
            &[Arg::str(&follower), Arg::str(&target)]
        ),
        "a stop ends the follow"
    );
    // An unknown tag pair answers false and changes nothing.
    assert!(!world.condition(
        "CScriptConditionTutorialFigureIsFollowing",
        &[Arg::str("NoSuchTag"), Arg::str(&target)]
    ));

    // --- FigureTeleportBack ----------------------------------------------------------------
    let tag = follower.clone();
    let home = figure_position(world.world(), &tag).expect("a position");
    let away = [home[0] + 20.0, home[1] + 20.0];
    world.action(
        "CScriptActionFigureTeleport",
        &[
            Arg::str(&tag),
            Arg::Num(f64::from(away[0])),
            Arg::Num(f64::from(away[1])),
            Arg::Int(0),
        ],
    );
    let moved = figure_position(world.world(), &tag).expect("still there");
    assert!(
        (moved[0] - away[0]).abs() < 0.01 && (moved[1] - away[1]).abs() < 0.01,
        "teleported to {away:?}, found {moved:?}"
    );
    world.action("CScriptActionTeleport2StoredPosition", &[Arg::str(&tag)]);
    let back = figure_position(world.world(), &tag).expect("still there");
    assert!(
        (back[0] - home[0]).abs() < 0.01 && (back[1] - home[1]).abs() < 0.01,
        "back at {home:?}, found {back:?}"
    );
    // A tag that never teleported is left alone.
    let other = target.clone();
    let before = figure_position(world.world(), &other);
    world.action("CScriptActionTeleport2StoredPosition", &[Arg::str(&other)]);
    assert_eq!(figure_position(world.world(), &other), before);

    // --- PlayerRtsUnitKillInRange{,ToEntity} -----------------------------------------------
    let rts_unit = gold
        .stack
        .iter_chunk(9006)
        .find_map(|resolved| sf2_data::UnitBase::of(resolved.record)?.id());
    let hero_unit = gold
        .stack
        .iter_chunk(9049)
        .find_map(|resolved| sf2_data::UnitBase::of(resolved.record)?.id());
    let (Some(rts_unit), Some(hero_unit)) = (rts_unit, hero_unit) else {
        eprintln!("skip: the layer stack has no unit record");
        return;
    };
    let spawn = |world: &mut sf2_game::World, unit: u32, category: u32, tag: &str, at| {
        world
            .spawn_figure(
                &gold.stack,
                sf2_game::Spawn {
                    unit: sf2_game::UnitRef { id: unit, category },
                    level: 1,
                    tag: Some(tag),
                    owner: Some("pl_Human"),
                    at,
                },
            )
            .expect("the figure is created")
    };
    let near = spawn(world.world_mut(), rts_unit, 2, "KillA", [300.0, 300.0]);
    let far = spawn(world.world_mut(), rts_unit, 2, "KillB", [340.0, 340.0]);
    let hero = spawn(world.world_mut(), hero_unit, 3, "KillHero", [300.5, 300.0]);
    world.action(
        "CScriptActionKillAllRTSUnits",
        &[
            Arg::str("pl_Human"),
            Arg::Num(300.0),
            Arg::Num(300.0),
            Arg::Num(2.0),
        ],
    );
    assert!(
        world.world().entity(near).is_some_and(|e| !e.alive),
        "the RTS unit in range dies"
    );
    assert!(
        world.world().entity(far).is_some_and(|e| e.alive),
        "the RTS unit out of range lives"
    );
    assert!(
        world.world().entity(hero).is_some_and(|e| e.alive),
        "a hero is no RTS unit"
    );
    // The entity form centres on the tag's position.
    world.action(
        "CScriptActionKillAllRTSUnits",
        &[Arg::str("pl_Human"), Arg::str("KillB"), Arg::Num(2.0)],
    );
    assert!(
        world.world().entity(far).is_some_and(|e| !e.alive),
        "the tag form kills around the tag"
    );

    // --- TeamSetCommonSight ---------------------------------------------------------------
    let team = world
        .world()
        .teams()
        .iter()
        .find(|team| team.kind != 0)
        .map(|team| (team.name.clone(), team.kind));
    let Some((team, kind)) = team else {
        eprintln!("skip: p302 has no named team");
        return;
    };
    world.action(
        "CScriptActionTeamSetCommonSight",
        &[Arg::str(&team), Arg::Int(1)],
    );
    assert!(
        world.world().common_sight(kind),
        "the team shares its sight"
    );
    world.action(
        "CScriptActionTeamSetCommonSight",
        &[Arg::str(&team), Arg::Int(0)],
    );
    assert!(!world.world().common_sight(kind), "and stops again");
    world.action(
        "CScriptActionTeamSetCommonSight",
        &[Arg::str("tm_NoSuchTeam"), Arg::Int(1)],
    );
    assert!(
        !world.world().common_sight(kind),
        "an unknown name changes nothing"
    );

    // --- MinimapAlert ---------------------------------------------------------------------
    let alerts = world.staging().alerts.len();
    world.action(
        "CScriptActionMinimapAlert",
        &[Arg::Num(12.0), Arg::Num(34.0), Arg::Int(2)],
    );
    let alert = *world.staging().alerts.last().expect("the point form lands");
    assert_eq!(
        alert,
        sf2_script::MinimapAlert {
            at: [12.0, 34.0],
            kind: 2
        }
    );
    let at = figure_position(world.world(), &target).expect("the tag's position");
    world.action(
        "CScriptActionMinimapAlert",
        &[Arg::str(&target), Arg::Int(4)],
    );
    let alert = *world.staging().alerts.last().expect("the tag form lands");
    assert_eq!(alert.at, at);
    assert_eq!(alert.kind, 4);
    assert_eq!(world.staging().alerts.len(), alerts + 2);

    // --- AtmoZoneChangeType ---------------------------------------------------------------
    let zone = world.world().atmo_zones().tags().next().map(str::to_string);
    let Some(zone) = zone else {
        eprintln!("skip: p302 carries no atmosphere zone");
        return;
    };
    world.action(
        "CScriptActionAtmoZoneChangeType",
        &[
            Arg::str(&zone),
            Arg::str("base/sound/00_atmoset_lake.xml"),
            Arg::str("base/sound/00_atmoset_lake_night.xml"),
        ],
    );
    let sets = world.world().atmo_zone(&zone).expect("the zone's sets");
    assert_eq!(sets.day, "base/sound/00_atmoset_lake.xml");
    assert_eq!(sets.night, "base/sound/00_atmoset_lake_night.xml");
    world.action(
        "CScriptActionAtmoZoneChangeType",
        &[
            Arg::str("NotAZone"),
            Arg::str("base/sound/00_atmoset_day.xml"),
            Arg::str("base/sound/00_atmoset_night.xml"),
        ],
    );
    assert!(world.world().atmo_zone("NotAZone").is_none());

    // None of the batch went to the unmodelled count.
    for class in [
        "CScriptActionTeleport2StoredPosition",
        "CScriptActionTeamSetCommonSight",
        "CScriptActionMinimapAlert",
        "CScriptConditionTutorialFigureIsFollowing",
        "CScriptActionFigureFollow",
        "CScriptActionKillAllRTSUnits",
        "CScriptActionAtmoZoneChangeType",
    ] {
        assert!(
            !world.unmodelled().keys().any(|key| key.ends_with(class)),
            "{class} is modelled"
        );
    }
}

/// Ten minutes of p302 on the real world: the batch-5 classes are no longer counted as unmodelled
/// (`target\sf2-effort\sf2swmapsR\batches.md` row 5). What is still unmodelled is printed - it is
/// the tail the later batches own.
#[test]
fn p302_ten_minutes_loses_the_batch_five_classes() {
    let Some(gold) = gold_with_prefix("p302") else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set or has no p302");
        return;
    };
    let host = gold.build(0x5F32_0005);
    let mut started = gold.world();
    started.start_campaign(&gold.stack, 26, Some([100.0, 100.0]));
    let mut world = GameWorld::with_stack(started, Rc::clone(&gold.stack));
    let mut main = host.main.borrow_mut();
    main.record_fires = true;
    let steps = 600 * STEPS_PER_SECOND;
    world.run(&mut main, steps);
    let unmodelled = world.unmodelled();
    println!(
        "p302 ten minutes: {} fires, {} distinct transitions",
        main.fire_log.len(),
        main.fired_transitions.len()
    );
    println!("unmodelled calls left: {unmodelled:#?}");
    for class in [
        "CScriptActionTeleport2StoredPosition",
        "CScriptActionTeamSetCommonSight",
        "CScriptActionMinimapAlert",
        "CScriptConditionTutorialFigureIsFollowing",
        "CScriptActionFigureFollow",
        "CScriptActionKillAllRTSUnits",
        "CScriptActionAtmoZoneChangeType",
    ] {
        assert!(
            !unmodelled.keys().any(|key| key.ends_with(class)),
            "{class} is still unmodelled"
        );
    }
    assert_eq!(world.world().tick(), steps);
}

/// The batch-six classes on a real map (`target\sf2-effort\sf2swmapsR\batches.md` row 6), one by
/// one (`SF2-SCRIPT-CMD-DEACTIVATECLAN`, `-KILLCOUNT`, `-MONEY`, `-DAYTIME`, `-WEATHER`,
/// `-LOOKBEHIND`, `-FIGURECASTSPELL`). `CScriptActionEntityLootAdd` of the row was modelled by the
/// loot lane already (`MODELLED_ACTIONS`, `SF2-LOOT-E-SCRIPT`).
#[test]
fn batch_six_classes_deactivate_count_and_cast() {
    let Some(gold) = gold_with_prefix("p301") else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set or has no p301");
        return;
    };
    let mut world = gold.game_world();

    // --- AiDeActivateClan -------------------------------------------------------------------
    let player = world
        .world()
        .players()
        .iter()
        .map(|row| row.name.clone())
        .find(|name| name != "pl_Human")
        .unwrap_or_else(|| "pl_Human".to_string());
    world.action("CScriptActionAiDeActivateClan", &[Arg::str(&player)]);
    assert_eq!(
        world
            .world()
            .clan_state(&player)
            .map(sf2_game::ClanState::state),
        Some(sf2_game::ActivationState::Deactivated),
        "{player}'s clan is deactivated"
    );
    // Activation sets state 2 again, as the engine's slot does.
    world.action("CScriptActionActivateClan", &[Arg::str(&player)]);
    assert_eq!(
        world
            .world()
            .clan_state(&player)
            .map(sf2_game::ClanState::state),
        Some(sf2_game::ActivationState::Active)
    );
    // A name the map has no player for changes nothing.
    world.action("CScriptActionAiDeActivateClan", &[Arg::str("NoSuchPlayer")]);
    assert!(world.world().clan_state("NoSuchPlayer").is_none());

    // --- PlayerSubMoney / PlayerHasMoney ----------------------------------------------------
    world.world_mut().give_money("pl_Human", 700);
    assert!(world.condition(
        "CScriptConditionPlayerHasMoney",
        &[Arg::str("pl_Human"), Arg::Int(700)]
    ));
    assert!(!world.condition(
        "CScriptConditionPlayerHasMoney",
        &[Arg::str("pl_Human"), Arg::Int(701)]
    ));
    world.action(
        "CScriptActionPlayerSubMoney",
        &[Arg::str("pl_Human"), Arg::Int(250)],
    );
    assert_eq!(world.world().money().amount("pl_Human"), 450);
    // A take floors at zero, and an unknown player is left alone.
    world.action(
        "CScriptActionPlayerSubMoney",
        &[Arg::str("pl_Human"), Arg::Int(10_000)],
    );
    assert_eq!(world.world().money().amount("pl_Human"), 0);
    world.action(
        "CScriptActionPlayerSubMoney",
        &[Arg::str("NoSuchPlayer"), Arg::Int(5)],
    );
    assert_eq!(world.world().money().amount("NoSuchPlayer"), 0);
    assert!(!world.condition(
        "CScriptConditionPlayerHasMoney",
        &[Arg::str("NoSuchPlayer"), Arg::Int(1)]
    ));

    // --- PlayerKillCountInc -----------------------------------------------------------------
    world.action(
        "CScriptActionPlayerKillCountInc",
        &[Arg::str("pl_Human"), Arg::Int(71), Arg::Int(2)],
    );
    world.action(
        "CScriptActionPlayerKillCountInc",
        &[Arg::str("pl_Human"), Arg::Int(71), Arg::Int(2)],
    );
    assert_eq!(world.world().kills().count("pl_Human", 71), 2);
    assert_eq!(world.world().kills().count("pl_Human", 72), 0);

    // --- IsDaytimeBetween -------------------------------------------------------------------
    world
        .world_mut()
        .set_day_time(sf2_game::DayTime::at_hour(10.0));
    assert!(world.condition(
        "CScriptConditionIsDaytimeBetween",
        &[Arg::Num(6.0), Arg::Num(20.0)]
    ));
    assert!(!world.condition(
        "CScriptConditionIsDaytimeBetween",
        &[Arg::Num(10.0), Arg::Num(11.0)]
    ));
    world
        .world_mut()
        .set_day_time(sf2_game::DayTime::at_hour(20.0));
    assert!(
        !world.condition(
            "CScriptConditionIsDaytimeBetween",
            &[Arg::Num(6.0), Arg::Num(20.0)]
        ),
        "20:00 is the window's end, not inside it"
    );
    world
        .world_mut()
        .set_day_time(sf2_game::DayTime::at_hour(21.5));
    assert!(!world.condition(
        "CScriptConditionIsDaytimeBetween",
        &[Arg::Num(6.0), Arg::Num(20.0)]
    ));

    // --- WeatherSet -------------------------------------------------------------------------
    world.action(
        "CScriptActionWeatherSet",
        &[
            Arg::str("base/sound/00_atmoset_lake.xml"),
            Arg::Int(1),
            Arg::Int(2_000),
        ],
    );
    let weather = world.world().weather().current().expect("a weather set");
    assert_eq!(weather.file, "base/sound/00_atmoset_lake.xml");
    assert!(weather.keep);
    assert_eq!(weather.fade_ticks(), 20);

    // --- ThirdPersonFigureLookAtDirection ---------------------------------------------------
    let tag = world
        .world()
        .entities()
        .iter()
        .find(|entity| entity.alive && entity.class == EntityClass::Figure)
        .and_then(|entity| entity.tag.clone())
        .expect("p301 places a tagged figure");
    world.action(
        "CScriptActionThirdPersonFigureLookAtDirection",
        &[Arg::str(&tag)],
    );
    assert_eq!(world.staging().camera_behind.as_deref(), Some(tag.as_str()));

    // --- FigureCastSpell (entity form and team form) ----------------------------------------
    let figures: Vec<(String, [f32; 2])> = world
        .world()
        .entities()
        .iter()
        .filter(|entity| entity.alive && entity.class == EntityClass::Figure)
        .filter_map(|entity| {
            entity
                .tag
                .clone()
                .map(|tag| (tag, [entity.position[0], entity.position[2]]))
        })
        .collect();
    let Some((caster, _)) = figures.first() else {
        eprintln!("skip: p301 places no tagged figure");
        return;
    };
    let Some((target, _)) = figures.get(1) else {
        eprintln!("skip: p301 places no second tagged figure");
        return;
    };
    let spell = world
        .world()
        .spell_table()
        .iter()
        .map(|def| def.record.id)
        .find(|id| {
            sf2_game::spells::class_of(*id).and_then(sf2_game::spells::family_of)
                == Some(sf2_game::Family::SingleDamage)
        })
        .expect("the Gold spell table has a single-damage spell");
    world.action(
        "CScriptActionFigureCastSpell",
        &[
            Arg::str(caster),
            Arg::Int(i32::try_from(spell).unwrap_or(0)),
            Arg::Num(1.0),
            Arg::str(target),
            Arg::Num(0.0),
            Arg::Num(0.0),
        ],
    );
    let events = world.world_mut().take_spell_events();
    assert!(
        !events.is_empty(),
        "a script cast of spell {spell} runs its effect at once"
    );
    // The team form has no caster entity: it is recorded as a request.
    let team = world
        .world()
        .teams()
        .first()
        .map(|team| team.name.clone())
        .unwrap_or_else(|| "tm_Team1".to_string());
    world.action(
        "CScriptActionFigureCastSpell",
        &[
            Arg::Int(i32::try_from(spell).unwrap_or(0)),
            Arg::Num(1.0),
            Arg::str(&team),
            Arg::str(""),
            Arg::Num(100.0),
            Arg::Num(200.0),
        ],
    );
    let request = world.staging().casts.last().expect("a team cast request");
    assert_eq!(request.spell, spell);
    assert_eq!(request.team, team);
    assert!(request.target.is_some(), "the action's point is the target");

    // None of the batch went to the unmodelled count.
    for class in [
        "CScriptActionAiDeActivateClan",
        "CScriptActionFigureCastSpell",
        "CScriptActionPlayerKillCountInc",
        "CScriptActionPlayerSubMoney",
        "CScriptConditionPlayerHasMoney",
        "CScriptConditionIsDaytimeBetween",
        "CScriptActionWeatherSet",
        "CScriptActionThirdPersonFigureLookAtDirection",
    ] {
        assert!(
            !world.unmodelled().keys().any(|key| key.ends_with(class)),
            "{class} is modelled"
        );
    }
}

/// Ten minutes on each of the batch-six maps (p303, p304, p300, p305): the batch-6 classes leave
/// the `unmodelled` count (`target\sf2-effort\sf2swmapsR\batches.md` row 6). What is still
/// unmodelled is printed - it is the tail the later batches own.
///
/// Heavy (`docs/TESTING.md`): four ten-minute runs, about two minutes.
#[test]
#[ignore = "heavy: four ten-minute map runs on p303/p304/p300/p305, about two minutes"]
fn the_batch_six_maps_ten_minutes_lose_the_batch_six_classes() {
    for prefix in ["p303", "p304", "p300", "p305"] {
        let Some(gold) = gold_with_prefix(prefix) else {
            eprintln!("skip: SPELLFORCE2_INSTALL is not set or has no {prefix}");
            continue;
        };
        let host = gold.build(0x5F32_0006);
        let mut started = gold.world();
        started.start_campaign(&gold.stack, 26, Some([100.0, 100.0]));
        let mut world = GameWorld::with_stack(started, Rc::clone(&gold.stack));
        let mut main = host.main.borrow_mut();
        main.record_fires = true;
        let steps = 600 * STEPS_PER_SECOND;
        world.run(&mut main, steps);
        let unmodelled = world.unmodelled();
        println!(
            "{prefix} ten minutes: {} fires, {} distinct transitions",
            main.fire_log.len(),
            main.fired_transitions.len()
        );
        println!("{prefix} unmodelled calls left: {unmodelled:#?}");
        for class in [
            "CScriptActionAiDeActivateClan",
            "CScriptActionFigureCastSpell",
            "CScriptActionPlayerKillCountInc",
            "CScriptActionPlayerSubMoney",
            "CScriptConditionPlayerHasMoney",
            "CScriptConditionIsDaytimeBetween",
            "CScriptActionWeatherSet",
            "CScriptActionThirdPersonFigureLookAtDirection",
            "CScriptActionEntityLootAdd",
        ] {
            assert!(
                !unmodelled.keys().any(|key| key.ends_with(class)),
                "{prefix}: {class} is still unmodelled"
            );
        }
        assert_eq!(world.world().tick(), steps);
    }
}

/// The batch-seven classes on a real map (`target\sf2-effort\sf2swmapsR\batches.md` row 7), one by
/// one: `FigureHasHate`/`FigureHateClear` (`SF2-SCRIPT-CMD-HATE`), `FogOfWarCloak`
/// (`-FOWCOVER`), `PlayerTeamTransfer` (`-PLAYERTEAMTRANSFER`) and `BuildingDestroy`
/// (`-KILLBUILDING`). `AiSetClanParameterMilitaryOffensive` is sf2ai3's (every AI action), not this
/// batch.
#[test]
fn batch_seven_classes_cover_hate_fog_team_and_buildings() {
    let Some(gold) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut world = gold.game_world();

    // --- FigureHasHate / FigureHateClear ----------------------------------------------------
    let figures: Vec<String> = world
        .world()
        .entities()
        .iter()
        .filter(|entity| entity.alive && entity.class == EntityClass::Figure)
        .filter_map(|entity| entity.tag.clone())
        .collect();
    let (Some(attacker), Some(victim)) = (figures.first(), figures.get(1)) else {
        eprintln!("skip: p300 places fewer than two tagged figures");
        return;
    };
    assert!(
        !world.condition("CScriptConditionScriptTagHasHate", &[Arg::str(attacker)]),
        "a figure that has not fought has no hate"
    );
    world.action(
        "CScriptActionAttack",
        &[Arg::str(attacker), Arg::str(victim)],
    );
    world.world_mut().step();
    assert!(
        world.condition("CScriptConditionScriptTagHasHate", &[Arg::str(attacker)]),
        "{attacker} chose a target, which is this world's hate (SF2-SCRIPT-CMD-HATE)"
    );
    assert!(
        !world.condition(
            "CScriptConditionScriptTagHasHate",
            &[Arg::str("no_such_tag")]
        ),
        "an unknown tag reads false"
    );
    world.action("CScriptActionClearAllHate", &[Arg::str(attacker)]);
    assert!(
        !world.condition("CScriptConditionScriptTagHasHate", &[Arg::str(attacker)]),
        "FigureHateClear forgets every target"
    );

    // --- FogOfWarCloak ----------------------------------------------------------------------
    world.action(
        "CScriptActionFOWDiscover",
        &[
            Arg::Int(3),
            Arg::Num(100.0),
            Arg::Num(200.0),
            Arg::Num(20.0),
            Arg::Num(0.0),
            Arg::Int(0),
        ],
    );
    assert!(
        !world.world().script_flags().reveals(3).is_empty(),
        "the reveal is recorded under its id"
    );
    world.action("CScriptActionFOWCover", &[Arg::Int(3)]);
    assert!(
        world.world().script_flags().reveals(3).is_empty(),
        "FogOfWarCloak covers the id's ground again"
    );
    // A reveal of another id is untouched, and covering an unknown id does nothing.
    world.action(
        "CScriptActionFOWDiscover",
        &[
            Arg::Int(4),
            Arg::Num(10.0),
            Arg::Num(20.0),
            Arg::Num(5.0),
            Arg::Num(0.0),
            Arg::Int(0),
        ],
    );
    world.action("CScriptActionFOWCover", &[Arg::Int(9)]);
    assert!(
        !world.world().script_flags().reveals(4).is_empty(),
        "another id keeps its reveal"
    );

    // --- PlayerTeamTransfer -----------------------------------------------------------------
    let player = world
        .world()
        .players()
        .iter()
        .map(|row| row.name.clone())
        .find(|name| world.world().player_team(name).is_some())
        .expect("p300 links a player to a team");
    let from = world
        .world()
        .player_team(&player)
        .expect("the player's team");
    let to = world
        .world()
        .teams()
        .iter()
        .map(|team| team.kind)
        .find(|kind| *kind != from)
        .expect("p300 has more than one team");
    let to_name = world
        .world()
        .teams()
        .iter()
        .find(|team| team.kind == to)
        .map(|team| team.name.clone())
        .expect("the team's name");
    world.action(
        "CScriptActionPlayerChangeTeam",
        &[Arg::str(&player), Arg::str(&to_name)],
    );
    assert_eq!(
        world.world().player_team(&player),
        Some(to),
        "{player} moved"
    );
    assert!(
        world
            .world()
            .entities()
            .iter()
            .filter(|entity| entity.owner.as_deref() == Some(player.as_str()))
            .all(|entity| entity.team == Some(to)),
        "every entity the player owns joined the new team"
    );
    // An unknown team name changes nothing.
    world.action(
        "CScriptActionPlayerChangeTeam",
        &[Arg::str(&player), Arg::str("tm_NoSuchTeam")],
    );
    assert_eq!(world.world().player_team(&player), Some(to));

    // --- BuildingDestroy --------------------------------------------------------------------
    let building = world
        .world()
        .entities()
        .iter()
        .find(|entity| {
            entity.alive && entity.class == EntityClass::Building && entity.tag.is_some()
        })
        .expect("p300 places a tagged building")
        .clone();
    let tag = building.tag.clone().expect("the building is tagged");
    world.action("CScriptActionKillBuilding", &[Arg::str(&tag)]);
    assert!(
        !world
            .world()
            .entity(building.id)
            .expect("the record stays")
            .alive,
        "the building left the world"
    );
    // A tag with no building changes nothing.
    world.action("CScriptActionKillBuilding", &[Arg::str("no_such_tag")]);
    // The team a script set is world state: it survives a state round trip (the save frame's own
    // round trip is crates/sf2-save/tests/roundtrip.rs).
    let mut writer = sf2_game::codec::Writer::new();
    world.world().write_state(&mut writer);
    let bytes = writer.finish();
    let mut reader = sf2_game::codec::Reader::new(&bytes);
    let copy = world
        .world()
        .read_state(&mut reader, &gold.stack)
        .expect("the world state reads");
    assert_eq!(copy.player_team(&player), Some(to));
    assert_eq!(copy.state_hash(), world.world().state_hash());
    for class in [
        "CScriptConditionScriptTagHasHate",
        "CScriptActionClearAllHate",
        "CScriptActionFOWCover",
        "CScriptActionPlayerChangeTeam",
        "CScriptActionKillBuilding",
    ] {
        assert!(
            !world.unmodelled().keys().any(|key| key.ends_with(class)),
            "{class} is modelled"
        );
    }
}

/// Every Shadow Wars campaign map, ten simulated minutes headless, printing the classes still
/// counted unmodelled (`target\sf2-effort\sf2swmapsR\batches.md`: the twenty campaign maps in
/// campaign order, p301 first). The batch-seven classes must have left the count on the four maps
/// that ask them (p306, p307, p309, p313); what remains is the next batch, printed as
/// `class | calls | maps`.
///
/// Heavy (`docs/TESTING.md`): twenty ten-minute runs, about ten minutes.
#[test]
#[ignore = "heavy: twenty ten-minute map runs (p300..p320), about ten minutes"]
fn every_shadow_wars_map_ten_minutes_prints_the_unmodelled_tail() {
    use std::collections::BTreeMap;
    let prefixes = [
        "p301", "p302", "p303", "p304", "p300", "p305", "p306", "p307", "p309", "p310", "p311",
        "p312", "p313", "p314", "p315", "p316", "p317", "p318", "p319", "p320",
    ];
    let mut left: BTreeMap<String, (u64, Vec<String>)> = BTreeMap::new();
    let mut ran = 0;
    for prefix in prefixes {
        let Some(gold) = gold_with_prefix(prefix) else {
            eprintln!("skip: SPELLFORCE2_INSTALL has no {prefix}");
            continue;
        };
        let host = gold.build(0x5F32_0007);
        let mut started = gold.world();
        started.start_campaign(&gold.stack, 26, Some([100.0, 100.0]));
        let mut world = GameWorld::with_stack(started, Rc::clone(&gold.stack));
        let mut main = host.main.borrow_mut();
        main.record_fires = true;
        let steps = 600 * STEPS_PER_SECOND;
        world.run(&mut main, steps);
        let unmodelled = world.unmodelled();
        println!(
            "{prefix} ten minutes: {} fires, {} distinct transitions",
            main.fire_log.len(),
            main.fired_transitions.len()
        );
        println!("{prefix} unmodelled calls left: {unmodelled:#?}");
        for (key, calls) in unmodelled {
            let class = key.split_once(' ').map_or(key.as_str(), |(_, class)| class);
            let row = left.entry(class.to_owned()).or_default();
            row.0 += calls;
            if !row.1.iter().any(|map| map == prefix) {
                row.1.push(prefix.to_owned());
            }
        }
        if matches!(prefix, "p306" | "p307" | "p309" | "p313") {
            for class in [
                "CScriptActionFOWCover",
                "CScriptActionClearAllHate",
                "CScriptConditionScriptTagHasHate",
                "CScriptActionPlayerChangeTeam",
                "CScriptActionKillBuilding",
            ] {
                assert!(
                    !unmodelled.keys().any(|key| key.ends_with(class)),
                    "{prefix}: {class} is still unmodelled"
                );
            }
        }
        assert_eq!(world.world().tick(), steps);
        ran += 1;
    }
    println!("{ran} maps ran; the unmodelled tail, class | calls | maps:");
    for (class, (calls, maps)) in &left {
        println!("{class} | {calls} | {}", maps.join(","));
    }
}
