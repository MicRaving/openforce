// SPDX-License-Identifier: GPL-3.0-or-later
//! The item store and the worn equipment survive a save (`SF2-SAVE`, `SF2-HEROES-A-EQUIP`): an
//! item taken from the store and equipped comes back worn after a load, and an item taken off
//! comes back in the store.
//!
//! Without `SPELLFORCE2_INSTALL` the test reports that it skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::rc::Rc;

use sf2_data::layers::LayerStack;
use sf2_game::inventory::item_type;
use sf2_game::{Pools, Who, DEFAULT_PLAYER};
use sf2_pak::products::Campaign;
use sf2_pak::profile::{Installs, ProductMount};
use sf2_save::campaign::{CampaignGame, Files};

const SEED: u64 = 0x5F32_0001;
/// A ring (9001 class 3): the campaign avatar's starting equipment leaves slot 3 free, so the
/// equip summand changes by exactly this item's own values.
const RING: u32 = 19;
/// A staff, only ever held in the store here.
const STAFF: u32 = 259;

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

fn equip_summand(game: &CampaignGame) -> Pools {
    game.game()
        .world()
        .stat_block(DEFAULT_PLAYER, Who::Avatar)
        .expect("the avatar has a pool block")
        .equip
}

#[test]
fn a_worn_item_and_the_store_it_came_from_survive_a_save() {
    let Some(gold) = Gold::open() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mut game = gold.new_game();
    let before = equip_summand(&game);
    let row = game.game().world().item(RING).expect("the ring is in 9001");
    // A ring: class 3, 10 armour / 20 health / 0 mana (`[data]`, SF2-DB-FIELD-9001).
    assert_eq!((row.kind, row.armour, row.health, row.mana), (3, 10, 20, 0));
    {
        let world = game.game_mut().world_mut();
        world.inventory_mut().give_item(
            DEFAULT_PLAYER,
            item_type::EQUIPMENT,
            i32::try_from(RING).unwrap(),
            1,
        );
        world.inventory_mut().give_item(
            DEFAULT_PLAYER,
            item_type::EQUIPMENT,
            i32::try_from(STAFF).unwrap(),
            1,
        );
    }
    let slot = game
        .game_mut()
        .world_mut()
        .equip_item(DEFAULT_PLAYER, Who::Avatar, RING)
        .expect("the ring is held");
    assert_eq!(slot, 3, "a ring goes in the first free ring slot");
    assert_eq!(
        game.game().world().inventory().item_count(
            DEFAULT_PLAYER,
            item_type::EQUIPMENT,
            i32::try_from(RING).unwrap(),
        ),
        0
    );
    let worn = equip_summand(&game);
    assert_eq!(worn.armour, before.armour + 10);
    assert_eq!(worn.health, before.health + 20);
    assert_eq!(worn.mana, before.mana);

    // Save, load: the worn ring is still worn and the staff still lies in the store.
    let bytes = game.save();
    let mut loaded = gold.load(&bytes);
    let world = loaded.game().world();
    assert_eq!(
        world
            .sheet(DEFAULT_PLAYER, Who::Avatar)
            .map(|s| s.equipment.item(3)),
        Some(Some(RING)),
        "the ring is still in its slot"
    );
    assert_eq!(
        world.inventory().item_count(
            DEFAULT_PLAYER,
            item_type::EQUIPMENT,
            i32::try_from(RING).unwrap(),
        ),
        0
    );
    assert_eq!(
        world.inventory().item_count(
            DEFAULT_PLAYER,
            item_type::EQUIPMENT,
            i32::try_from(STAFF).unwrap(),
        ),
        1,
        "the staff is still in the store"
    );
    assert_eq!(equip_summand(&loaded), worn);

    // Taking the ring off puts it into the store, and that survives too.
    assert_eq!(
        loaded
            .game_mut()
            .world_mut()
            .unequip_item(DEFAULT_PLAYER, Who::Avatar, 3),
        Some(RING)
    );
    let bytes = loaded.save();
    let reloaded = gold.load(&bytes);
    let world = reloaded.game().world();
    assert_eq!(
        world
            .sheet(DEFAULT_PLAYER, Who::Avatar)
            .map(|s| s.equipment.item(3)),
        Some(None),
        "the ring slot is empty"
    );
    assert_eq!(
        world.inventory().item_count(
            DEFAULT_PLAYER,
            item_type::EQUIPMENT,
            i32::try_from(RING).unwrap(),
        ),
        1
    );
    assert_eq!(equip_summand(&reloaded), before);
}
