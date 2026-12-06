// SPDX-License-Identifier: GPL-3.0-or-later
//! The player kits a map carries and what handing one over does (`SF2-RTS-KITTRANSFER`,
//! `SF2-WORLD-ECONOMY`): chunk `1004`'s goods records, the type-13 templates of chunks
//! `1006`/`1007`, the headquarter's starting workers and the one-shot destruction of the kit.
//!
//! The maps are the Gold install's: `p301_iron_fields` (the tutorial headquarter arrives by kit)
//! and `p300_westguard` (a kit with goods and fourteen buildings). Without `SPELLFORCE2_INSTALL`
//! the tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf2_data::layers::LayerStack;
use sf2_game::goods::LABELLED;
use sf2_game::{EntityClass, EntityId, Product, Spawn, UnitRef, World};
use sf2_pak::products::Campaign;
use sf2_pak::profile::{Installs, ProductMount};

const REALM_HEADQUARTER: u32 = 131;
const REALM_CRAFTSMAN: u32 = 69;
const HUMAN: &str = "pl_Human";

fn install() -> Option<PathBuf> {
    let raw = std::env::var("SPELLFORCE2_INSTALL").ok()?;
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

struct Fixture {
    _mount: ProductMount,
    stack: LayerStack,
    map: sf2_map::Map,
}

/// The Gold map whose key ends in `name` (e.g. `p301_iron_fields.map`), or `None` without the
/// install or the map.
fn fixture(name: &str) -> Option<Fixture> {
    let install = install()?;
    let installs = Installs::with_roots(Some(install), None, None);
    let mount = installs.open_campaign(Campaign::ShadowWars).ok()?;
    let key = mount
        .mount()
        .keys()
        .into_iter()
        .find(|key| key.to_ascii_lowercase().replace('\\', "/").ends_with(name))?
        .to_owned();
    let image = mount.read(&key).expect("the map image");
    let map = sf2_map::Map::parse(&image).expect("the map parses");
    let stack = LayerStack::from_mount(&mount).expect("the Gold layers stack");
    Some(Fixture {
        _mount: mount,
        stack,
        map,
    })
}

fn load_world(fixture: &Fixture) -> World {
    World::load(&fixture.map, &fixture.stack, Product::Gold).expect("the world loads")
}

fn xz(world: &World, id: EntityId) -> [f32; 2] {
    let e = world.entity(id).expect("the entity");
    [e.position[0], e.position[2]]
}

fn craftsmen_of(world: &World, player: &str) -> Vec<EntityId> {
    world
        .entities()
        .iter()
        .filter(|e| {
            e.alive
                && e.class == EntityClass::Figure
                && e.owner.as_deref() == Some(player)
                && e.unit.is_some_and(|unit| unit.id == REALM_CRAFTSMAN)
        })
        .map(|e| e.id)
        .collect()
}

#[test]
fn the_store_reads_p301s_kits_and_their_templates() {
    let Some(fixture) = fixture("p301_iron_fields.map") else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let world = load_world(&fixture);
    let kits = world.kits();
    // The map's eleven kit records (`probe\kitfig.py p301`), all of them named by chunk 1004.
    assert_eq!(kits.len(), 11, "{:?}", kits.names().collect::<Vec<_>>());
    // `pk_GiveTutorialHQ` names one building: 131 RealmHeadquarter at (516, 420), type-14 = 5.
    let hq = kits.kit("pk_GiveTutorialHQ").expect("the tutorial HQ kit");
    assert!(hq.items().is_empty());
    assert_eq!(hq.members().len(), 1);
    let member = hq.members()[0];
    assert_eq!(member.workers(), 5, "the HQ's starting-worker aspect");
    let building = world
        .entity(member.id())
        .expect("the member is a world entity");
    assert_eq!(building.kind, REALM_HEADQUARTER);
    let at = xz(&world, member.id());
    assert!(
        (at[0] - 516.4).abs() < 1.0 && (at[1] - 420.5).abs() < 1.0,
        "the HQ at {at:?}"
    );
    // The normal path's HQ kit carries the building and 27 figures.
    let normal = kits.kit("pk_ihatebe").expect("the normal HQ kit");
    assert_eq!(
        normal.members().len(),
        28,
        "131 plus 27 figures (`probe\\kitfig.py`)"
    );
    assert_eq!(
        normal
            .members()
            .iter()
            .filter(|member| world.entity(member.id()).unwrap().class == EntityClass::Figure)
            .count(),
        27
    );
    // A kit with neither a template nor goods exists: `pk_Start` is the human's team link.
    let start = kits.kit("pk_Start").expect("the link kit");
    assert!(start.items().is_empty() && start.members().is_empty());
    // Every node is a deposit, wood (kind 2) included: 1,231 on `p301_iron_fields` (16 stone,
    // 16 silver, 15 lenya, 1,184 trees).
    assert_eq!(world.deposits().len(), 1231);
    assert_eq!(
        world
            .deposits()
            .iter()
            .filter(|deposit| deposit.goods == 2)
            .count(),
        1184
    );
    assert_eq!(
        world
            .deposits()
            .iter()
            .filter(|deposit| LABELLED.contains(&deposit.goods))
            .count(),
        47
    );
}

#[test]
fn the_tutorial_headquarter_arrives_by_its_kit() {
    let Some(fixture) = fixture("p301_iron_fields.map") else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let mut world = load_world(&fixture);
    world.set_aggro_enabled(false);
    let before_craftsmen = craftsmen_of(&world, HUMAN).len();
    let hq = world.kits().kit("pk_GiveTutorialHQ").unwrap().members()[0].id();
    // The building is on a neutral team: nobody owns it until the transfer, which is why a
    // campaign map's RTS starts with ownership and not with a switch (`SF2-WORLD-ECONOMY`).
    assert_eq!(world.entity(hq).unwrap().owner, None);
    assert_eq!(world.population(HUMAN).limit, 0);
    let entities_before = world.entities().len();
    let goods_before = LABELLED
        .iter()
        .map(|kind| world.goods(HUMAN, *kind))
        .collect::<Vec<_>>();

    let done = world
        .transfer_kit(Some(&fixture.stack), HUMAN, "pk_GiveTutorialHQ")
        .expect("the map carries the kit");
    assert_eq!(done.buildings, 1);
    assert_eq!(done.figures, 0);
    assert_eq!(done.workers, 5);
    assert!(done.goods.is_empty(), "the kit record has no items");

    // The player owns the headquarter at (516, 420), and its unit limit is 10.
    let building = world.entity(hq).unwrap();
    assert_eq!(building.owner.as_deref(), Some(HUMAN));
    assert_eq!(building.kind, REALM_HEADQUARTER);
    assert_eq!(world.population(HUMAN).limit, 10);
    // Five craftsmen (unit 69) stand at it.
    let craftsmen = craftsmen_of(&world, HUMAN);
    assert_eq!(craftsmen.len(), before_craftsmen + 5);
    let at = xz(&world, hq);
    for id in &craftsmen {
        let spot = xz(&world, *id);
        assert!(
            (spot[0] - at[0]).hypot(spot[1] - at[1]) < 1.0,
            "a craftsman at {spot:?}, the HQ at {at:?}"
        );
    }
    assert_eq!(world.entities().len(), entities_before + 5);
    assert_eq!(
        LABELLED
            .iter()
            .map(|kind| world.goods(HUMAN, *kind))
            .collect::<Vec<_>>(),
        goods_before
    );

    // A kit is one-shot: the second transfer changes nothing at all.
    let hash = world.state_hash();
    assert!(
        world
            .transfer_kit(Some(&fixture.stack), HUMAN, "pk_GiveTutorialHQ")
            .is_none(),
        "the kit was destroyed by the first transfer"
    );
    assert_eq!(world.state_hash(), hash);
    assert_eq!(craftsmen_of(&world, HUMAN).len(), before_craftsmen + 5);
    assert_eq!(world.entities().len(), entities_before + 5);
}

#[test]
fn the_kits_goods_and_buildings_change_hands_on_p300() {
    let Some(fixture) = fixture("p300_westguard.map") else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let mut world = load_world(&fixture);
    world.set_aggro_enabled(false);
    // `pk_Beast` on p300: 15 buildings for the beast team (`pl_Beasts`), and the items
    // (2, 1500), (3, 1500), (1, 3000), (4, 3000), (5, 3000) (`probe\kitfig.py p300`; the reader
    // finds one building more than the probe's 14).
    let members: Vec<EntityId> = world
        .kits()
        .kit("pk_Beast")
        .expect("the beast kit")
        .members()
        .iter()
        .map(|member| member.id())
        .collect();
    assert_eq!(members.len(), 15, "{members:?}");
    for id in &members {
        let entity = world.entity(*id).unwrap();
        assert_eq!(entity.class, EntityClass::Building);
        assert_eq!(entity.owner.as_deref(), Some("pl_Beasts"));
    }
    assert_eq!(world.goods(HUMAN, 1), 0);
    let done = world
        .transfer_kit(Some(&fixture.stack), HUMAN, "pk_Beast")
        .expect("the map carries the kit");
    assert_eq!(done.buildings, 15);
    assert_eq!(done.goods.len(), 5);
    for id in &members {
        assert_eq!(world.entity(*id).unwrap().owner.as_deref(), Some(HUMAN));
    }
    assert_eq!(world.goods(HUMAN, 1), 3000);
    assert_eq!(world.goods(HUMAN, 2), 1500, "wood is a goods kind too");
    assert_eq!(world.goods(HUMAN, 3), 1500);
    assert_eq!(world.goods(HUMAN, 4), 3000);
    assert_eq!(world.goods(HUMAN, 5), 3000);
}

#[test]
fn a_figure_spawned_into_a_kit_waits_for_its_transfer() {
    let Some(fixture) = fixture("p301_iron_fields.map") else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let mut world = load_world(&fixture);
    world.set_aggro_enabled(false);
    // `pk_Give` is the tutorial's hand-over kit: no map template, and the three craftsmen are
    // spawned into it (`tutorial.lua`: `FigureRtsKitSpawn{PlayerKit="pk_Give"}`, then
    // `PlayerKitTransfer{pk_Give}`).
    let worker = world
        .spawn_figure(
            &fixture.stack,
            Spawn {
                unit: UnitRef {
                    id: REALM_CRAFTSMAN,
                    category: 2,
                },
                level: 1,
                tag: Some("KitWorker"),
                owner: None,
                at: [500.0, 400.0],
            },
        )
        .expect("the worker is built from its record");
    world.attach_to_kit("pk_Give", worker);
    assert_eq!(world.entity(worker).unwrap().owner, None);
    let done = world
        .transfer_kit(Some(&fixture.stack), HUMAN, "pk_Give")
        .expect("the map carries `pk_Give`");
    assert_eq!((done.buildings, done.figures), (0, 1));
    assert_eq!(
        world.entity(worker).unwrap().owner.as_deref(),
        Some(HUMAN),
        "the transfer gives the figure the player"
    );
    assert!(world
        .transfer_kit(Some(&fixture.stack), HUMAN, "pk_Give")
        .is_none());
}

#[test]
fn the_transfer_state_survives_a_save_and_a_load() {
    let Some(fixture) = fixture("p301_iron_fields.map") else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let mut world = load_world(&fixture);
    world.set_aggro_enabled(false);
    let worker = world
        .spawn_figure(
            &fixture.stack,
            Spawn {
                unit: UnitRef {
                    id: REALM_CRAFTSMAN,
                    category: 2,
                },
                level: 1,
                tag: Some("KitWorker"),
                owner: None,
                at: [500.0, 400.0],
            },
        )
        .expect("the worker is built from its record");
    world.attach_to_kit("pk_Give", worker);
    let hq = world.kits().kit("pk_GiveTutorialHQ").unwrap().members()[0].id();
    assert!(world
        .transfer_kit(Some(&fixture.stack), HUMAN, "pk_GiveTutorialHQ")
        .is_some());

    // A fresh world of the same map, patched with the saved state (`SF2-SAVE-REBUILD`).
    let mut writer = sf2_game::codec::Writer::new();
    world.write_state(&mut writer);
    let bytes = writer.finish();
    let fresh = load_world(&fixture);
    let mut reader = sf2_game::codec::Reader::new(&bytes);
    let mut back = fresh
        .read_state(&mut reader, &fixture.stack)
        .expect("the state reads back");
    assert_eq!(reader.remaining(), 0);
    assert_eq!(back.state_hash(), world.state_hash());

    // The destroyed kit stays destroyed, and the figure spawned into `pk_Give` still waits for
    // its own transfer.
    assert!(back
        .transfer_kit(Some(&fixture.stack), HUMAN, "pk_GiveTutorialHQ")
        .is_none());
    assert_eq!(back.entity(hq).unwrap().owner.as_deref(), Some(HUMAN));
    let done = back
        .transfer_kit(Some(&fixture.stack), HUMAN, "pk_Give")
        .expect("the kit is still there after the load");
    assert_eq!(done.figures, 1);
    assert_eq!(back.entity(worker).unwrap().owner.as_deref(), Some(HUMAN));
}

#[test]
fn two_transfers_of_the_same_kit_give_the_same_state() {
    let Some(fixture) = fixture("p301_iron_fields.map") else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let mut a = load_world(&fixture);
    let mut b = load_world(&fixture);
    for state in [&mut a, &mut b] {
        state.set_aggro_enabled(false);
        state.transfer_kit(Some(&fixture.stack), HUMAN, "pk_GiveTutorialHQ");
        state.transfer_kit(Some(&fixture.stack), HUMAN, "pk_ihatebe");
    }
    assert_eq!(a.state_hash(), b.state_hash());
    assert_eq!(a.goods(HUMAN, 1), b.goods(HUMAN, 1));
}
