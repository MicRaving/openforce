// SPDX-License-Identifier: GPL-3.0-or-later
//! The player kits a map carries (`SF2-RTS-KITTRANSFER`, `SF2-SKIRMISH-KIT`): chunk `1004`'s
//! goods records and the entities whose **type-13 text** names one of them.
//!
//! A kit is two things the map stores apart:
//!
//! - a `CGdPlayerKit` record in chunk `1004` ([`crate::World::kits`]' successor here): the kit's
//!   name as its type-1 tag aspect and its goods items (`{u8 kind, u16 value}`, kinds 1/4/5 =
//!   stone/silver/lenya, 2/3 = wood/mithril), read by `src: 0x00855AE0 [decomp]`
//!   (`SF2-MAP-PLAYERKIT`);
//! - the **buildings (chunk `1006`) and figures (chunk `1007`) whose type-13 text aspect spells
//!   the kit's name** (`CGdAspectText`, read by `src: 0x0084DD60 [decomp]`) - the map author's
//!   hand-over templates. `src: 0x007E4A20 [decomp]` compares that text against the kit name
//!   (`0x0042C830` after the aspect read `src: 0x0084DB90 [decomp]`).
//!
//! The transfer that hands a kit over is [`crate::World::transfer_kit`]; this module only reads
//! the map's side of it and states the headquarter -> worker table the transfer spawns from.
//!
//! Measured on `p301_iron_fields.map`: the kit records hold 11 names, and `pk_GiveTutorialHQ`
//! names one **building** (131 RealmHeadquarter at `(516, 420)`, type-14 aspect = 5),
//! `pk_ihatebe` one building and 27 figures, `pk_Outcast`-style kits none.

use std::collections::BTreeMap;

use sf2_map::entity::{ASPECT_TEXT, ASPECT_WORKER};
use sf2_map::{Buildings, Figures, Map, PlayerKits};

use crate::world::{Entity, EntityClass, EntityId};

/// A headquarter row's starting worker: building id -> the faction's worker unit id
/// (`src: 0x00853D10 [decomp]`: `0x83->0x45` 131->69, `0x93->0x52` 147->82, `0xA3->0x53`
/// 163->83, `0xA8->0x7D` 168->125, `0xB1->0x7E` 177->126, `0xBF->0x9E` 191->158).
///
/// The six worker unit ids are exactly [`crate::goods::WORKER_UNITS`], so the table says which
/// faction a headquarter belongs to rather than introducing a new set.
pub const WORKER_OF_BUILDING: [(u16, u32); 6] = [
    (131, 69),
    (147, 82),
    (163, 83),
    (168, 125),
    (177, 126),
    (191, 158),
];

/// The prefix the **second** start kit's name carries (`src: 0x00B77518 [data]`: `gd_`).
pub const SECOND_START_PREFIX: &str = "gd_";

/// The name of the second start kit the session start hands over after the team-link kit
/// (`src: 0x007C97B0 [decomp]`): `gd_` followed by the string the avatar sheet carries
/// (`0x007C55B0` reads the `std::string` at sheet `+0x20`, the character's name).
///
/// The port has no character name (`Sheet` keeps none, and there is no character-creation screen
/// yet), so a headless campaign start passes `""` and the name is `"gd_"`. No shipped map carries a
/// kit of that name (`crates/sf2-game/tests/campaignstart.rs` censuses every Shadow Wars and
/// Dragon Storm campaign map), so the second transfer pays and moves nothing on the shipped data.
#[must_use]
pub fn second_start_kit(avatar_name: &str) -> String {
    format!("{SECOND_START_PREFIX}{avatar_name}")
}

/// The worker a headquarter of this building row spawns on a kit transfer, when the row is one of
/// the six (`src: 0x00853D10 [decomp]`).
#[must_use]
pub fn worker_of_building(id: u16) -> Option<u32> {
    WORKER_OF_BUILDING
        .iter()
        .find(|(building, _)| *building == id)
        .map(|(_, worker)| *worker)
}

/// One entity a kit names, with the count its type-14 aspect carries (0 for a figure and for a
/// building without the aspect).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KitMember {
    id: EntityId,
    workers: u16,
}

impl KitMember {
    /// The entity; its id never shifts after load.
    #[must_use]
    pub fn id(&self) -> EntityId {
        self.id
    }

    /// How many starting workers its type-14 aspect carries (`CGdAspectInitialWorkerSpwan`,
    /// `src: 0x00853F40 [decomp]`: one `u16` on the map path).
    #[must_use]
    pub fn workers(&self) -> u16 {
        self.workers
    }
}

/// One kit: the goods items chunk `1004` gives it and the entities whose type-13 text names it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Kit {
    items: Vec<(u8, u16)>,
    members: Vec<KitMember>,
    activates: bool,
}

impl Kit {
    /// The kit's items in record order: `(goods kind, amount)`.
    #[must_use]
    pub fn items(&self) -> &[(u8, u16)] {
        &self.items
    }

    /// Does handing the kit over switch on a receiver that is not active (the kit record's last
    /// word, object `+0x74`, `SF2-AI-SKIRMISH`)?
    #[must_use]
    pub fn activates(&self) -> bool {
        self.activates
    }

    /// The entities the kit names, in load order (figures before buildings, chunk order inside).
    #[must_use]
    pub fn members(&self) -> &[KitMember] {
        &self.members
    }
}

/// What a kit transfer handed over.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KitTransfer {
    /// The buildings whose owner changed.
    pub buildings: u32,
    /// The figures whose owner changed.
    pub figures: u32,
    /// The starting workers the buildings' type-14 aspects spawned.
    pub workers: u32,
    /// The goods the kit's item list paid into the player's stock.
    pub goods: Vec<(u8, u16)>,
    /// The kit switches on a receiver that is not active yet ([`Kit::activates`]).
    pub activates: bool,
}

/// The map's kits, by name: the goods records of chunk `1004` and the type-13 templates of chunks
/// `1006`/`1007`.
///
/// The store is map data: every load rebuilds it from the same map. What changes at runtime - a
/// kit handed over, a figure spawned into one - is the world's economy state
/// ([`crate::World::transfer_kit`], [`crate::World::attach_to_kit`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Kits {
    kits: BTreeMap<String, Kit>,
}

impl Kits {
    /// Read the map's kits: chunk `1004`'s records (name and items) and the type-13 name of every
    /// building and figure record, in record order.
    ///
    /// `entities` is the world's list in load order (objects, figures, buildings, portals), so the
    /// i-th figure of the map is the i-th [`EntityClass::Figure`] entry and the i-th building the
    /// i-th [`EntityClass::Building`] entry - both chunks are parsed again here to read the
    /// name aspects the entity list does not keep.
    #[must_use]
    pub fn read(map: &Map, entities: &[Entity]) -> Self {
        let mut kits: BTreeMap<String, Kit> = BTreeMap::new();
        if let Some(chunk) = map.chunk(crate::world::ID_KITS) {
            if let Ok(table) = PlayerKits::parse(chunk.raw()) {
                for kit in table.kits() {
                    let entry = kits.entry(kit.tag().to_owned()).or_default();
                    entry.activates |= kit.flag() != 0;
                    if entry.items.is_empty() {
                        entry.items = kit
                            .items()
                            .iter()
                            .map(|item| (item.kind(), item.value()))
                            .collect();
                    }
                }
            }
        }
        let figures: Vec<EntityId> = entities
            .iter()
            .filter(|entity| entity.class == EntityClass::Figure)
            .map(|entity| entity.id)
            .collect();
        if let Some(chunk) = map.chunk(crate::world::ID_FIGURES) {
            if let Ok(table) = Figures::parse(chunk.raw()) {
                for (figure, id) in table.figures().iter().zip(&figures) {
                    let entity = figure.entity();
                    if let Some(name) = kit_name(entity) {
                        kits.entry(name.to_owned())
                            .or_default()
                            .members
                            .push(KitMember {
                                id: *id,
                                workers: worker_count(entity),
                            });
                    }
                }
            }
        }
        let buildings: Vec<EntityId> = entities
            .iter()
            .filter(|entity| entity.class == EntityClass::Building)
            .map(|entity| entity.id)
            .collect();
        if let Some(chunk) = map.chunk(crate::world::ID_BUILDINGS) {
            if let Ok(table) = Buildings::parse(chunk.raw()) {
                for (building, id) in table.buildings().iter().zip(&buildings) {
                    let entity = building.entity();
                    if let Some(name) = kit_name(entity) {
                        kits.entry(name.to_owned())
                            .or_default()
                            .members
                            .push(KitMember {
                                id: *id,
                                workers: worker_count(entity),
                            });
                    }
                }
            }
        }
        Self { kits }
    }

    /// The kit of that name, when the map defines one.
    #[must_use]
    pub fn kit(&self, name: &str) -> Option<&Kit> {
        self.kits.get(name)
    }

    /// The kit names, sorted.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.kits.keys().map(String::as_str)
    }

    /// How many kits the map defines.
    #[must_use]
    pub fn len(&self) -> usize {
        self.kits.len()
    }

    /// Is the map without kit records?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.kits.is_empty()
    }
}

/// The name an entity's type-13 aspect carries, when it has one (`CGdAspectText`).
fn kit_name(entity: &sf2_map::Entity) -> Option<&str> {
    entity
        .aspects()
        .iter()
        .find(|aspect| aspect.kind() == ASPECT_TEXT)
        .and_then(sf2_map::Aspect::text)
}

/// The count of an entity's type-14 aspect, 0 when it has none
/// (`CGdAspectInitialWorkerSpwan`, `src: 0x00853F40 [decomp]`).
fn worker_count(entity: &sf2_map::Entity) -> u16 {
    entity
        .aspects()
        .iter()
        .find(|aspect| aspect.kind() == ASPECT_WORKER)
        .and_then(sf2_map::Aspect::worker)
        .map_or(0, sf2_map::entity::Worker::second)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;

    #[test]
    fn the_worker_table_is_the_six_headquarters_of_the_worker_set() {
        assert_eq!(WORKER_OF_BUILDING.len(), 6);
        for (building, worker) in WORKER_OF_BUILDING {
            assert_eq!(worker_of_building(building), Some(worker));
            assert!(
                crate::goods::is_worker(worker),
                "{building} spawns {worker}, which is not a worker unit"
            );
        }
        assert_eq!(worker_of_building(131), Some(69));
        assert_eq!(worker_of_building(191), Some(158));
        assert_eq!(worker_of_building(130), None, "a farm spawns no worker");
        assert_eq!(worker_of_building(0), None);
    }

    #[test]
    fn the_second_start_kit_is_the_sheets_name_under_the_gd_prefix() {
        assert_eq!(second_start_kit(""), "gd_", "a headless run has no name");
        assert_eq!(second_start_kit("Andurielle"), "gd_Andurielle");
        assert_eq!(SECOND_START_PREFIX, "gd_");
    }

    #[test]
    fn a_store_without_a_map_is_empty() {
        let kits = Kits::default();
        assert!(kits.is_empty());
        assert_eq!(kits.kit("pk_Start"), None);
        assert_eq!(kits.names().count(), 0);
    }
}
