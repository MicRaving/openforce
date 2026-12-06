// SPDX-License-Identifier: GPL-3.0-or-later
//! The campaign session start of the human entry (`SF2-SKIRMISH-CAMPAIGNSTART`, `SF2-AI-SKIRMISH`): a new
//! game runs the session start (`src: 0x007A72E0 [decomp]`) before the avatar exists - the
//! team-link kit is transferred, then the second start kit - and neither the load nor a platform
//! switch pays a kit (`SF2-WORLD-ECONOMY`).
//!
//! Without `SPELLFORCE2_INSTALL` the tests report that they skipped.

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
use sf2_game::kits::second_start_kit;
use sf2_game::skirmish::PLACEHOLDER_HALL;
use sf2_game::{new_game_template, template_id_in, EntityClass, Product, World, DEFAULT_PLAYER};
use sf2_pak::products::Campaign;
use sf2_pak::profile::{Installs, ProductMount};

const AVATAR: &str = "pl_HumanAvatar";

struct Gold {
    mount: Rc<ProductMount>,
    stack: Rc<LayerStack>,
}

impl Gold {
    /// The Gold install mounted for one campaign (Shadow Wars: `base`; Dragon Storm: `addon1`).
    fn open(campaign: Campaign) -> Option<Gold> {
        let root =
            PathBuf::from(std::env::var_os("SPELLFORCE2_INSTALL").filter(|v| !v.is_empty())?);
        if !root.is_dir() {
            return None;
        }
        let mount = Installs::with_roots(Some(root), None, None)
            .open_campaign(campaign)
            .expect("the Gold install mounts");
        let stack = LayerStack::from_mount(&mount).expect("the Gold layers stack");
        Some(Gold {
            mount: Rc::new(mount),
            stack: Rc::new(stack),
        })
    }

    /// The map keys of the install that end in `name`, lower case.
    fn map_key(&self, name: &str) -> Option<&str> {
        self.mount
            .mount()
            .keys()
            .into_iter()
            .find(|key| key.to_ascii_lowercase().replace('\\', "/").ends_with(name))
    }

    fn image(&self, key: &str) -> Vec<u8> {
        self.mount.read(key).expect("the map image")
    }

    /// The campaign map keys the mount lists, sorted.
    fn campaign_maps(&self) -> Vec<String> {
        self.mount
            .mount()
            .keys()
            .into_iter()
            .filter(|key| {
                let lower = key.to_ascii_lowercase().replace('\\', "/");
                lower.ends_with(".map") && lower.contains("map/campaign")
            })
            .map(str::to_owned)
            .collect()
    }

    /// The player template the campaign's new-game dialog names (`SF2-HEROES-A-TEMPLATE`).
    fn template(&self, campaign: Campaign) -> u32 {
        let source = new_game_template(campaign).expect("the campaign's new-game page");
        let xml = self
            .mount
            .read(source.dialog)
            .expect("the new-game dialog file");
        template_id_in(&String::from_utf8_lossy(&xml), source.key).expect("the template id")
    }

    fn world(&self, key: &str) -> World {
        let image = self.image(key);
        let map = sf2_map::Map::parse(&image).expect("the map parses");
        World::load(&map, &self.stack, Product::Gold).expect("the world loads")
    }
}

fn goods(world: &World) -> Vec<(u8, i64)> {
    (1..=5)
        .map(|kind| (kind, world.goods(DEFAULT_PLAYER, kind)))
        .collect()
}

/// The goods a kit record pays, as the `goods` view reports them.
fn paid(items: &[(u8, u16)]) -> Vec<(u8, i64)> {
    (1..=5)
        .map(|kind| {
            let amount = items
                .iter()
                .filter(|(item, _)| *item == kind)
                .map(|(_, value)| i64::from(*value))
                .sum();
            (kind, amount)
        })
        .collect()
}

#[test]
fn the_start_of_iron_fields_runs_the_session_start_of_its_empty_kit() {
    let Some(gold) = Gold::open(Campaign::ShadowWars) else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let key = gold.map_key("p301_iron_fields.map").expect("the map");
    let mut world = gold.world(key);
    // The human's team link names the empty start kit (`SF2-SKIRMISH-MAPDATA`).
    let kit = world
        .team_kit(DEFAULT_PLAYER)
        .expect("the human's link")
        .to_owned();
    assert_eq!(kit, "pk_Start", "the census of the campaign maps");
    let items = world
        .kits()
        .kit(&kit)
        .expect("the kit record")
        .items()
        .to_vec();
    assert!(items.is_empty(), "pk_Start pays nothing");

    let before = goods(&world);
    let template = gold.template(Campaign::ShadowWars);
    let made = world.start_campaign(&gold.stack, template, Some([500.0, 400.0]));
    assert_eq!(made.len(), 1, "the avatar");
    assert_eq!(world.living_tagged(AVATAR).count(), 1);
    // The session start ran: the kit is one-shot and destroyed, so it cannot pay twice.
    assert!(
        world
            .transfer_kit(Some(&gold.stack), DEFAULT_PLAYER, &kit)
            .is_none(),
        "the session start already transferred {kit}"
    );
    assert_eq!(goods(&world), before, "an empty kit changes no stock");
    assert_eq!(world.goods(DEFAULT_PLAYER, 1), 0);
    // `pk_Start` names no placeholder hall either, so no headquarters is placed.
    assert!(world
        .kits()
        .kit(&kit)
        .unwrap()
        .members()
        .iter()
        .all(|member| world.entity(member.id()).unwrap().kind != u32::from(PLACEHOLDER_HALL)));
}

#[test]
fn the_start_of_winterlight_peak_pays_what_its_team_link_kit_carries() {
    let Some(gold) = Gold::open(Campaign::DragonStorm) else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let key = gold.map_key("p401_winterlight_peak.map").expect("the map");
    let mut world = gold.world(key);
    let kit = world
        .team_kit(DEFAULT_PLAYER)
        .expect("the human's link")
        .to_owned();
    let record = world.kits().kit(&kit).expect("the kit record");
    let items = record.items().to_vec();
    let members: Vec<_> = record
        .members()
        .iter()
        .map(|member| {
            let entity = world.entity(member.id()).expect("a world entity");
            (member.id(), entity.class)
        })
        .collect();
    let buildings = members
        .iter()
        .filter(|(_, class)| *class == EntityClass::Building)
        .count();
    let figures = members
        .iter()
        .filter(|(_, class)| *class == EntityClass::Figure)
        .count();
    let template = gold.template(Campaign::DragonStorm);
    let made = world.start_campaign(&gold.stack, template, Some([200.0, 200.0]));
    assert!(!made.is_empty(), "the avatar (and the template's heroes)");
    assert_eq!(world.living_tagged(AVATAR).count(), 1);

    // The team link's kit paid exactly its items, and it moved the entities it names.
    assert_eq!(goods(&world), paid(&items), "{kit} on {key}");
    assert!(world
        .transfer_kit(Some(&gold.stack), DEFAULT_PLAYER, &kit)
        .is_none());
    for (id, _) in &members {
        assert_eq!(
            world.entity(*id).map(|entity| entity.owner.clone()),
            Some(Some(DEFAULT_PLAYER.to_owned())),
            "the session start handed the kit's entity over"
        );
    }
    eprintln!(
        "{key}: kit {kit} paid {} items, moved {buildings} buildings and {figures} figures",
        items.len()
    );
    // The second start kit is a name no shipped map carries.
    let second = second_start_kit("");
    assert_eq!(second, "gd_");
    assert!(world.kits().kit(&second).is_none(), "no {second} on {key}");
}

/// The census behind the report's before/after table: every Shadow Wars and Dragon Storm campaign
/// map's human entry, its team-link kit and what the session start would pay and move there.
///
/// It loads the 31 campaign maps of both products (about five seconds on the Gold install) and
/// prints one line per map, `--nocapture` for the table.
#[test]
#[allow(clippy::too_many_lines)]
fn every_campaign_maps_human_entry_and_its_start_kit() {
    let Some(sw) = Gold::open(Campaign::ShadowWars) else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let Some(ds) = Gold::open(Campaign::DragonStorm) else {
        eprintln!("skipped: the Dragon Storm product does not mount");
        return;
    };
    // Both products' mounts list every campaign map (each mounts the whole Gold install), so a key
    // is censused once and loaded on its own product: `addon1` maps on Dragon Storm, the rest on
    // Shadow Wars.
    let mut maps = 0usize;
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for gold in [&sw, &ds] {
        for key in gold.campaign_maps() {
            if !seen.insert(key.clone()) {
                continue;
            }
            let gold = if key.to_ascii_lowercase().starts_with("addon1") {
                &ds
            } else {
                &sw
            };
            let world = gold.world(&key);
            let mut kit = None;
            for link in world.teams().iter().flat_map(|team| team.links.iter()) {
                if link.player == DEFAULT_PLAYER {
                    kit = Some(link.kit.clone());
                }
            }
            let Some(kit) = kit.filter(|kit| !kit.is_empty() && kit != "None") else {
                eprintln!("{key}: the human has no kit link");
                continue;
            };
            let (items, buildings, halls, figures) = world.kits().kit(&kit).map_or_else(
                || (Vec::new(), 0, 0, 0),
                |record| {
                    let mut buildings = 0;
                    let mut halls = 0;
                    let mut figures = 0;
                    for member in record.members() {
                        let Some(entity) = world.entity(member.id()) else {
                            continue;
                        };
                        match entity.class {
                            EntityClass::Building => {
                                buildings += 1;
                                if entity.kind == u32::from(PLACEHOLDER_HALL) {
                                    halls += 1;
                                }
                            }
                            EntityClass::Figure => figures += 1,
                            _ => {}
                        }
                    }
                    (record.items().to_vec(), buildings, halls, figures)
                },
            );
            // No campaign map's human kit names a placeholder hall: the campaign start places no
            // headquarters, so it consumes no race (`SF2-SKIRMISH-CAMPAIGNSTART`).
            assert_eq!(halls, 0, "{key}: {kit} names a placeholder hall");
            // No map carries the second start kit's name either: its transfer pays nothing.
            assert!(
                world.kits().kit(&second_start_kit("")).is_none(),
                "{key} carries the second start kit"
            );
            let after = paid(&items);
            let changed =
                after.iter().any(|(_, amount)| *amount != 0) || buildings > 0 || figures > 0;
            eprintln!(
                "{key}: kit {kit}, goods 0/0/0 -> {}/{}/{}, buildings {buildings}, figures {figures}, {}",
                after[0].1,
                after[3].1,
                after[4].1,
                if changed { "changes the start" } else { "no change" }
            );
            maps += 1;
        }
    }
    assert_eq!(maps, 31, "the campaign maps of both products");
}
