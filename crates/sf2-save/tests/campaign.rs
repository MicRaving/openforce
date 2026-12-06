// SPDX-License-Identifier: GPL-3.0-or-later
//! The campaign flow headless on the Gold install (`SF2-WORLD-TRAVEL`): a new Shadow Wars game on
//! P301, the portal to P302 with the avatar's data carried, the way back to the stored platform,
//! the script path of the owner's trace, determinism and the campaign save.
//!
//! Without `SPELLFORCE2_INSTALL` the tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::rc::Rc;

use sf2_data::layers::LayerStack;
use sf2_game::{
    resource, Command, EntityClass, EntityId, QuestState, Spawn, TravelRequest, UnitRef, Who,
    DEFAULT_PLAYER,
};
use sf2_pak::products::Campaign;
use sf2_pak::profile::{Installs, ProductMount};
use sf2_save::campaign::{CampaignError, CampaignGame, Files};
use sf2_script::Arg;

const AVATAR: &str = "pl_HumanAvatar";
const P302: &str = "base/map/Campaign/P302_Norimar.map";
const SEED: u64 = 0x5F32_0001;

struct Gold {
    mount: Rc<ProductMount>,
    stack: Rc<LayerStack>,
}

impl Gold {
    fn open() -> Option<Gold> {
        let root =
            PathBuf::from(std::env::var_os("SPELLFORCE2_INSTALL").filter(|v| !v.is_empty())?);
        if !root.is_dir() {
            return None;
        }
        let mount = Installs::with_roots(Some(root), None, None)
            .open_campaign(Campaign::ShadowWars)
            .expect("the Gold install mounts");
        let stack = LayerStack::from_mount(&mount).expect("the Gold layers stack");
        Some(Gold {
            mount: Rc::new(mount),
            stack: Rc::new(stack),
        })
    }

    fn files(&self) -> Files {
        let mount = Rc::clone(&self.mount);
        Rc::new(move |key: &str| mount.read(key).ok())
    }

    fn new_game(&self) -> CampaignGame {
        CampaignGame::start(
            Campaign::ShadowWars,
            Rc::clone(&self.stack),
            self.files(),
            SEED,
            None,
        )
        .expect("a new campaign")
    }

    fn load(&self, bytes: &[u8]) -> CampaignGame {
        CampaignGame::load(bytes, Rc::clone(&self.stack), self.files()).expect("the save loads")
    }
}

fn avatar(game: &CampaignGame) -> EntityId {
    game.game()
        .world()
        .living_tagged(AVATAR)
        .next()
        .expect("the avatar")
        .id
}

fn position(game: &CampaignGame, id: EntityId) -> [f32; 2] {
    let p = game.game().world().entity(id).unwrap().position;
    [p[0], p[2]]
}

/// Something to carry: experience, items, goods, a quest, a hero, a claimed travel stone and a
/// hurt avatar. Returns the hero's unit id.
fn equip(gold: &Gold, game: &mut CampaignGame) -> u32 {
    let hero_id = gold
        .stack
        .iter_chunk(9049)
        .filter_map(|r| sf2_data::UnitBase::of(r.record)?.id())
        .min()
        .expect("a hero record");
    let at = position(game, avatar(game));
    let avatar = avatar(game);
    let world = game.game_mut().world_mut();
    world.add_avatar_xp(DEFAULT_PLAYER, 1_000);
    world.inventory_mut().give_item(DEFAULT_PLAYER, 3, 250, 2);
    world
        .inventory_mut()
        .transfer_good(DEFAULT_PLAYER, resource::LENYA, 300);
    world.quests_mut().set(
        DEFAULT_PLAYER,
        "OpenForceTestQuest",
        QuestState::ACTIVE,
        false,
    );
    world
        .spawn_figure(
            &gold.stack,
            Spawn {
                unit: UnitRef {
                    id: hero_id,
                    category: 3,
                },
                level: 2,
                tag: Some("pl_HumanTestHero"),
                owner: Some(DEFAULT_PLAYER),
                at,
            },
        )
        .expect("the hero");
    // A rostered hero with a worn amulet and his own skills, spawned from the roster.
    world
        .add_hero(&gold.stack, DEFAULT_PLAYER, 8)
        .expect("Bor joins");
    world
        .spawn_hero(&gold.stack, DEFAULT_PLAYER, "HeroBor", at)
        .expect("Bor spawns");
    world.equip(DEFAULT_PLAYER, Who::Hero(0), 2, 154);
    assert!(world.claim_travel_stones(DEFAULT_PLAYER, "RS_ForestShrine") == 1);
    assert_eq!(
        world.claim_travel_stones(DEFAULT_PLAYER, "RS_ForestShrine"),
        0,
        "a stone is claimed once"
    );
    if let Some(stats) = world.entity_mut(avatar).and_then(|e| e.stats.as_mut()) {
        stats.health = (stats.health / 2.0).max(1.0);
    }
    hero_id
}

/// The portal object of the current map with this tag.
fn portal(game: &CampaignGame, tag: &str) -> EntityId {
    game.game()
        .world()
        .living_tagged(tag)
        .find(|e| e.class == EntityClass::Object)
        .expect("the portal object")
        .id
}

/// Open a portal with the scripts' own action, as often as its counter says.
fn force_open(game: &mut CampaignGame, tag: &str) -> EntityId {
    let id = portal(game, tag);
    while !game.game().world().portal_open(id) {
        let class = if game.game().world().portal_counter(id) > Some(0) {
            "CScriptActionPortalEnable"
        } else {
            "CScriptActionPortalDisable"
        };
        game.script_action(class, &[Arg::str(tag)]);
    }
    id
}

/// New game, scripts two seconds, something to carry, then the portal to P302 used by an order.
fn to_norimar(gold: &Gold) -> CampaignGame {
    let mut game = gold.new_game();
    assert!(
        game.build_failures().is_empty(),
        "{:?}",
        game.build_failures()
    );
    for _ in 0..20 {
        assert_eq!(game.step().expect("a step"), None);
    }
    equip(gold, &mut game);
    game.script_action("CScriptActionPlatformTravelEnable", &[Arg::Int(1)]);
    let door = force_open(&mut game, "Portal_Norimar");
    let at = position(&game, door);
    let avatar = avatar(&game);
    game.game_mut().world_mut().teleport(avatar, at);
    game.game_mut()
        .world_mut()
        .push_command(Command::UsePortal {
            entity: avatar,
            portal: door,
        });
    let leg = game.step().expect("the travel").expect("a travel");
    assert!(leg.to.to_ascii_lowercase().contains("p302_norimar"));
    assert!(!leg.restored);
    game
}

#[test]
fn a_campaign_save_at_the_start_round_trips() {
    let Some(gold) = Gold::open() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut game = gold.new_game();
    // The session start transferred the human's team-link kit (`pk_Start`, empty) and placed the
    // avatar before the scripts ran; no load pays a kit (`SF2-WORLD-ECONOMY`).
    assert_eq!(game.game().world().goods(DEFAULT_PLAYER, 1), 0);
    assert_eq!(
        game.game()
            .world()
            .owned_count(DEFAULT_PLAYER, EntityClass::Building),
        0
    );
    let saved = game.save();
    let mut loaded = gold.load(&saved);
    assert_eq!(loaded.hashes(), game.hashes(), "a save at the start");
    assert_eq!(loaded.map(), game.map());
    assert_eq!(loaded.journey(), game.journey());
    for _ in 0..100 {
        assert_eq!(game.step().unwrap(), loaded.step().unwrap());
    }
    assert_eq!(loaded.hashes(), game.hashes(), "100 steps later");
    assert_eq!(loaded.game().world().goods(DEFAULT_PLAYER, 1), 0);
}

#[test]
fn a_new_shadow_wars_campaign_starts_on_iron_fields() {
    let Some(gold) = Gold::open() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let game = gold.new_game();
    assert!(game.map().ends_with("P301_Iron_Fields.map"));
    assert!(
        game.build_failures().is_empty(),
        "{:?}",
        game.build_failures()
    );
    assert!(!game.host().main.borrow().machines.is_empty());
    let world = game.game().world();
    assert_eq!(world.portals().len(), 4);
    assert!(world.portals().iter().all(|p| world.portal_open(p.entity)));
    assert_eq!(world.party_members(DEFAULT_PLAYER), vec![avatar(&game)]);
    // Template 26 of the new-game dialog: Andurielle, level 1, `Basic Character` (500 / 500)
    // plus the items 172 and 173 (110 / 110 / 10).
    let stats = world.entity(avatar(&game)).unwrap().stats.as_ref().unwrap();
    assert_eq!(
        (stats.max_health(), stats.max_mana(), stats.armour),
        (610.0, 610.0, 10.0)
    );
    let block = world.stat_block(DEFAULT_PLAYER, Who::Avatar).unwrap();
    assert_eq!(
        (block.equip.health, block.equip.mana, block.equip.armour),
        (110, 110, 10)
    );
    assert_eq!(world.avatar_xp(DEFAULT_PLAYER).unwrap().level, 1);
}

#[test]
fn the_portal_to_norimar_carries_the_avatar_and_builds_its_scripts() {
    let Some(gold) = Gold::open() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut before = gold.new_game();
    for _ in 0..20 {
        before.step().expect("a step");
    }
    equip(&gold, &mut before);
    let carried = before.game().world().party(DEFAULT_PLAYER);
    assert_eq!(carried.figures.len(), 3, "the avatar and the heroes");

    let game = to_norimar(&gold);
    assert!(
        game.build_failures().is_empty(),
        "{:?}",
        game.build_failures()
    );
    assert!(!game.host().main.borrow().machines.is_empty());
    let world = game.game().world();
    let party = world.party(DEFAULT_PLAYER);
    assert_eq!(party.xp, carried.xp);
    assert_eq!(party.items, carried.items);
    assert_eq!(party.goods, carried.goods);
    assert_eq!(party.stones, carried.stones);
    assert!(party
        .quests
        .iter()
        .any(|(quest, _)| quest == "OpenForceTestQuest"));
    assert_eq!(party.figures.len(), 3);
    let rpg = party.rpg.as_ref().expect("the roster travels");
    assert_eq!(Some(rpg), carried.rpg.as_ref());
    assert_eq!(rpg.heroes[&0].sheet.equipment.item(2), Some(154));
    assert!(world
        .figure_of(DEFAULT_PLAYER, rpg.heroes[&0].sheet.unit)
        .is_some());
    for (now, was) in party.figures.iter().zip(&carried.figures) {
        assert_eq!(
            (now.unit, now.level, &now.tag),
            (was.unit, was.level, &was.tag)
        );
        // The avatar regenerates during the one step that carried out the travel.
        let (mut now, was) = (now.stats.clone().unwrap(), was.stats.clone().unwrap());
        assert!(now.health >= was.health && now.health < was.health + 10.0);
        now.health = was.health;
        assert_eq!(now, was);
    }
    let point = world.portal_point("NorimarSued").expect("the entry point");
    assert_eq!(position(&game, avatar(&game)), point);
    assert_eq!(
        game.visited().collect::<Vec<_>>(),
        ["base\\map\\campaign\\p301_iron_fields.map"]
    );

    let again = to_norimar(&gold);
    assert_eq!(game.hashes(), again.hashes(), "deterministic");
}

#[test]
fn a_save_after_the_travel_loads_equal_and_the_stored_platform_comes_back() {
    let Some(gold) = Gold::open() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut game = to_norimar(&gold);
    for _ in 0..20 {
        assert_eq!(game.step().expect("a step"), None);
    }
    let saved = game.save();
    assert_eq!(
        CampaignGame::saved_campaign(&saved).unwrap(),
        Campaign::ShadowWars
    );
    let mut loaded = gold.load(&saved);
    assert_eq!(loaded.hashes(), game.hashes());
    assert_eq!(loaded.journey(), game.journey());
    for _ in 0..100 {
        assert_eq!(game.step().unwrap(), loaded.step().unwrap());
    }
    assert_eq!(loaded.hashes(), game.hashes(), "100 steps later");

    // Back to Iron Fields through the script path: the platform is restored as it was left.
    let carried = game.game().world().party(DEFAULT_PLAYER);
    let args = [
        Arg::str(DEFAULT_PLAYER),
        Arg::str("base/map/Campaign/P301_Iron_Fields.map"),
        Arg::str("TestPortalEnd"),
    ];
    for g in [&mut game, &mut loaded] {
        g.script_action("CScriptActionPlayerSwitchPlatform", &args);
        let leg = g.pending_travel().expect("back").expect("a travel");
        assert!(leg.restored, "visited before");
    }
    assert_eq!(game.hashes(), loaded.hashes());
    let world = game.game().world();
    assert!(
        world.portal_open(portal(&game, "Portal_Norimar")),
        "the platform kept the portal the test opened"
    );
    assert_eq!(
        world.living_tagged(AVATAR).count(),
        1,
        "the avatar that left is gone, the one that came is there"
    );
    assert_eq!(world.party(DEFAULT_PLAYER).xp, carried.xp);
    assert_eq!(world.party(DEFAULT_PLAYER).rpg, carried.rpg);
    assert_eq!(loaded.game().world().party(DEFAULT_PLAYER).rpg, carried.rpg);
    assert_eq!(world.party(DEFAULT_PLAYER).quests, carried.quests);
    assert_eq!(
        position(&game, avatar(&game)),
        world.portal_point("TestPortalEnd").unwrap()
    );
}

#[test]
fn the_traced_script_travel_reaches_norimar_and_a_bad_target_changes_nothing() {
    let Some(gold) = Gold::open() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut game = gold.new_game();
    for _ in 0..20 {
        game.step().expect("a step");
    }
    let hashes = game.hashes();
    for (map, point) in [
        (P302, "NoSuchPoint"),
        ("base/map/Campaign/Nowhere.map", "x"),
    ] {
        let refused = game.travel(&TravelRequest {
            player: DEFAULT_PLAYER.to_owned(),
            map: map.to_owned(),
            point: point.to_owned(),
        });
        assert!(matches!(
            refused,
            Err(CampaignError::NoPoint { .. } | CampaignError::MissingMap(_))
        ));
        assert_eq!(game.hashes(), hashes);
        assert!(game.visited().next().is_none());
    }
    // `CScriptActionPlayerSwitchPlatform('pl_Human', '...P302_Norimar.map', 'TestPortalEnd')`
    // (`[trace 2026-12-02-s1]`).
    game.script_action(
        "CScriptActionPlayerSwitchPlatform",
        &[
            Arg::str(DEFAULT_PLAYER),
            Arg::str(P302),
            Arg::str("TestPortalEnd"),
        ],
    );
    let leg = game.step().expect("the travel").expect("a travel");
    assert_eq!(leg.to, P302);
    assert_eq!(
        position(&game, avatar(&game)),
        game.game().world().portal_point("TestPortalEnd").unwrap()
    );
}

#[test]
fn a_figure_ordered_to_a_shut_portal_stays_and_an_open_one_is_walked_to() {
    let Some(gold) = Gold::open() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut game = gold.new_game();
    for _ in 0..20 {
        game.step().expect("a step");
    }
    game.script_action("CScriptActionPlatformTravelEnable", &[Arg::Int(1)]);
    let door = force_open(&mut game, "Portal_Norimar");
    game.script_action("CScriptActionPortalDisable", &[Arg::str("Portal_Norimar")]);
    assert!(!game.game().world().portal_open(door));
    let avatar = avatar(&game);
    let at = position(&game, door);
    game.game_mut().world_mut().teleport(avatar, at);
    assert!(game
        .game_mut()
        .world_mut()
        .use_portal(avatar, door)
        .is_err());
    force_open(&mut game, "Portal_Norimar");
    // From the map's own entry point of that side, walking.
    let start = [at[0] - 8.0, at[1]];
    game.game_mut().world_mut().teleport(avatar, start);
    game.game_mut()
        .world_mut()
        .push_command(Command::UsePortal {
            entity: avatar,
            portal: door,
        });
    let mut travelled = None;
    for _ in 0..200 {
        if let Some(leg) = game.step().expect("a step") {
            travelled = Some(leg);
            break;
        }
    }
    assert!(travelled.expect("the walk arrives").to.contains("P302"));
}
