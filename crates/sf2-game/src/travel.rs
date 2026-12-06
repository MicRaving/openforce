// SPDX-License-Identifier: GPL-3.0-or-later
//! Portals, travel stones and travel requests (`SF2-WORLD-TRAVEL`).
//!
//! A portal is an object with the portal aspect (type 22): a target map, a target point and a UI
//! string, and a **disable counter** that is the only thing that switches it. The map stores the
//! counter (`src: 0x007EEF50 [decomp]`), `PortalDisable` raises it and `PortalEnable` lowers it
//! (`src: 0x007EEC30`, `0x007EEC50 [decomp]`), and a portal is open while it is zero
//! (`src: 0x00809630 [decomp]`). A figure that uses an open portal with an empty target map is
//! moved to the target point of the same platform; with a target map its player travels
//! (`src: 0x00809630 [decomp]`). The driver of the travel is the campaign layer: the world only
//! queues the [`TravelRequest`].
//!
//! A travel stone is an object with the travel-stone aspect (type 23): a stone name, a journey-stone
//! UI tag and a map UI tag (`[data]` the 169 shipped aspects). `PlayerTravelStoneAdd` claims it for
//! a player once (`src: 0x008639C0`, `0x0082A2C0 [decomp]`).

use std::collections::{BTreeMap, BTreeSet};

use sf2_map::AspectBody;

use crate::codec::{codec_struct, Codec, CodecError, Reader, Writer};
use crate::world::{Command, EntityClass, EntityId, World};

/// The distance at which a figure ordered to a portal uses it. The walk job of the original
/// (`src: 0x00873260 [decomp]`) asks for a goal with the numbers 1 and 5; their exact meaning was
/// not read, so this is a **stand-in** of 5 world units.
pub const PORTAL_RANGE: f32 = 5.0;

/// A portal's record: the object that carries the aspect and what it points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortalLink {
    /// The object.
    pub entity: EntityId,
    /// The target map, install-relative (`base/map/Campaign/P302_Norimar.map`); empty for a portal
    /// that moves within the platform.
    pub target_map: String,
    /// The name of the target portal point (chunk `1012`) on that map.
    pub target_point: String,
    /// The UI string tag of the destination.
    pub ui: String,
}

/// A travel stone's record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoneInfo {
    /// The object.
    pub entity: EntityId,
    /// The stone's name, which `PlayerTravelStoneAdd` passes as its tag (`[data]`).
    pub name: String,
    /// The journey-stone UI tag.
    pub ui: String,
    /// The map's UI tag.
    pub map_ui: String,
}

/// A travel stone a player has claimed: what travels with the player.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct KnownStone {
    /// The stone's name.
    pub name: String,
    /// The journey-stone UI tag.
    pub ui: String,
    /// The map's UI tag.
    pub map_ui: String,
}

/// A player asked to leave for another map (or another point of this one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TravelRequest {
    /// The player.
    pub player: String,
    /// The target map, install-relative, as the record or the script spells it.
    pub map: String,
    /// The name of the target portal point.
    pub point: String,
}

/// Why a figure could not use a portal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortalRefusal {
    /// The entity is no portal.
    NotAPortal,
    /// The figure is not a living figure that a player owns.
    NoTraveller,
    /// The disable counter is not zero.
    Closed,
    /// `PlayerTravelDisable` is in force (`[data GdsActionsHealthManaItemsMoneyResourcesXP.lua]`:
    /// it forbids leaving the platform by stones or portals).
    TravelDisabled,
    /// The figure is farther than [`PORTAL_RANGE`].
    TooFar,
    /// A portal within the platform names a point the map does not have.
    NoPoint,
}

/// The travel records of the map, rebuilt by every load.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TravelRecords {
    pub(crate) portals: Vec<PortalLink>,
    pub(crate) stones: Vec<StoneInfo>,
}

impl TravelRecords {
    /// Take the travel aspects of one object; `counter` receives the portal's map counter.
    pub(crate) fn read(&mut self, id: EntityId, entity: &sf2_map::Entity, state: &mut TravelState) {
        for aspect in entity.aspects() {
            match aspect.body() {
                AspectBody::Portal(portal) => {
                    let [target_map, target_point, ui] = portal.names().clone();
                    // Version 1 stores "enabled", version 2 the counter itself
                    // (`src: 0x007EEF50 [decomp]`).
                    let counter = if portal.version() == 1 {
                        i32::from(portal.value() == 0)
                    } else {
                        i32::try_from(portal.value()).unwrap_or(i32::MAX)
                    };
                    state.counters.insert(id.0, counter);
                    self.portals.push(PortalLink {
                        entity: id,
                        target_map,
                        target_point,
                        ui,
                    });
                }
                AspectBody::TravelStone(stone) => {
                    let [name, ui, map_ui] = stone.names().clone();
                    self.stones.push(StoneInfo {
                        entity: id,
                        name,
                        ui,
                        map_ui,
                    });
                }
                _ => {}
            }
        }
    }
}

/// What travel can change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TravelState {
    /// Portal object -> disable counter.
    pub(crate) counters: BTreeMap<u32, i32>,
    /// Claimed travel stone objects.
    pub(crate) claimed: BTreeSet<u32>,
    /// Player -> the stones claimed, in claim order.
    pub(crate) known: BTreeMap<String, Vec<KnownStone>>,
    /// Requests waiting for the campaign, in order.
    pub(crate) requests: Vec<TravelRequest>,
    /// Figure -> the portal it was ordered to.
    pub(crate) orders: BTreeMap<u32, u32>,
}

codec_struct!(KnownStone { name, ui, map_ui });
codec_struct!(TravelRequest { player, map, point });
codec_struct!(TravelState {
    counters,
    claimed,
    known,
    requests,
    orders,
});

impl World {
    /// Every portal of the map, in entity order.
    #[must_use]
    pub fn portals(&self) -> &[PortalLink] {
        &self.travel_records.portals
    }

    /// The portal record of an entity.
    #[must_use]
    pub fn portal(&self, entity: EntityId) -> Option<&PortalLink> {
        self.travel_records
            .portals
            .iter()
            .find(|portal| portal.entity == entity)
    }

    /// The portal's disable counter (`None` for no portal).
    #[must_use]
    pub fn portal_counter(&self, entity: EntityId) -> Option<i32> {
        self.travel.counters.get(&entity.0).copied()
    }

    /// Is the portal open (its counter zero)?
    #[must_use]
    pub fn portal_open(&self, entity: EntityId) -> bool {
        self.portal_counter(entity) == Some(0)
    }

    /// `PortalEnable` / `PortalDisable`: lower or raise the counter of every portal object the tag
    /// names (`src: 0x00863EB0`, `0x00863E20 [decomp]`). Returns how many portals changed.
    pub fn switch_portals(&mut self, tag: &str, enable: bool) -> usize {
        let ids: Vec<u32> = self
            .entities_tagged(tag)
            .filter(|e| e.class == EntityClass::Object)
            .map(|e| e.id.0)
            .collect();
        let mut changed = 0;
        for id in ids {
            if let Some(counter) = self.travel.counters.get_mut(&id) {
                *counter = if enable {
                    counter.saturating_sub(1)
                } else {
                    counter.saturating_add(1)
                };
                changed += 1;
            }
        }
        changed
    }

    /// Every travel stone of the map, in entity order.
    #[must_use]
    pub fn travel_stones(&self) -> &[StoneInfo] {
        &self.travel_records.stones
    }

    /// `PlayerTravelStoneAdd(player, tag)`: claim every unclaimed stone the tag names - its name
    /// or its object's tag - for a player the map knows (`src: 0x008639C0`, `0x0082A2C0 [decomp]`).
    /// Returns how many were claimed.
    pub fn claim_travel_stones(&mut self, player: &str, tag: &str) -> usize {
        if !self.has_player(player) {
            return 0;
        }
        let found: Vec<(u32, KnownStone)> = self
            .travel_records
            .stones
            .iter()
            .filter(|stone| {
                stone.name == tag
                    || self
                        .entity(stone.entity)
                        .and_then(|e| e.tag.as_deref())
                        .is_some_and(|t| t == tag)
            })
            .map(|stone| {
                (
                    stone.entity.0,
                    KnownStone {
                        name: stone.name.clone(),
                        ui: stone.ui.clone(),
                        map_ui: stone.map_ui.clone(),
                    },
                )
            })
            .collect();
        let mut claimed = 0;
        for (id, stone) in found {
            if self.travel.claimed.insert(id) {
                let known = self.travel.known.entry(player.to_owned()).or_default();
                if !known.contains(&stone) {
                    known.push(stone);
                }
                claimed += 1;
            }
        }
        claimed
    }

    /// The stones a player has claimed, in claim order.
    #[must_use]
    pub fn known_stones(&self, player: &str) -> &[KnownStone] {
        self.travel.known.get(player).map_or(&[], Vec::as_slice)
    }

    /// The position `[x, z]` of the portal point of this name (chunk `1012`).
    #[must_use]
    pub fn portal_point(&self, name: &str) -> Option<[f32; 2]> {
        self.entities_tagged(name)
            .find(|e| e.class == EntityClass::Portal)
            .map(|e| [e.position[0], e.position[2]])
    }

    /// The first portal point of the map in chunk order.
    #[must_use]
    pub fn first_portal_point(&self) -> Option<[f32; 2]> {
        self.entities()
            .iter()
            .find(|e| e.class == EntityClass::Portal)
            .map(|e| [e.position[0], e.position[2]])
    }

    /// Queue a travel request (`PlayerMapTravel`, `src: 0x00863DE0 [decomp]`): the player must be
    /// one the map knows. The campaign takes it after the step.
    pub fn request_travel(&mut self, player: &str, map: &str, point: &str) -> bool {
        if !self.has_player(player) {
            return false;
        }
        self.travel.requests.push(TravelRequest {
            player: player.to_owned(),
            map: map.to_owned(),
            point: point.to_owned(),
        });
        true
    }

    /// The requests waiting.
    #[must_use]
    pub fn travel_requests(&self) -> &[TravelRequest] {
        &self.travel.requests
    }

    /// Take the waiting requests.
    pub fn take_travel_requests(&mut self) -> Vec<TravelRequest> {
        std::mem::take(&mut self.travel.requests)
    }

    /// The figure uses the portal now (`src: 0x00809630 [decomp]`): an open portal, a living owned
    /// figure within [`PORTAL_RANGE`], and platform travel not disabled for a portal that leaves
    /// the map. A portal within the platform moves the figure at once; another one queues the
    /// owner's travel.
    ///
    /// # Errors
    ///
    /// [`PortalRefusal`] names why nothing happened.
    pub fn use_portal(&mut self, figure: EntityId, portal: EntityId) -> Result<(), PortalRefusal> {
        let link = self
            .portal(portal)
            .cloned()
            .ok_or(PortalRefusal::NotAPortal)?;
        let (owner, from) = self
            .entity(figure)
            .filter(|e| e.class == EntityClass::Figure && e.alive)
            .and_then(|e| Some((e.owner.clone()?, [e.position[0], e.position[2]])))
            .ok_or(PortalRefusal::NoTraveller)?;
        if !self.portal_open(portal) {
            return Err(PortalRefusal::Closed);
        }
        if !self.within_portal_range(from, portal) {
            return Err(PortalRefusal::TooFar);
        }
        if link.target_map.is_empty() {
            let at = self
                .portal_point(&link.target_point)
                .ok_or(PortalRefusal::NoPoint)?;
            self.teleport(figure, at);
            return Ok(());
        }
        if self.script_flags().travel() == Some(false) {
            return Err(PortalRefusal::TravelDisabled);
        }
        self.travel.requests.push(TravelRequest {
            player: owner,
            map: link.target_map,
            point: link.target_point,
        });
        Ok(())
    }

    fn within_portal_range(&self, from: [f32; 2], portal: EntityId) -> bool {
        self.entity(portal).is_some_and(|e| {
            (e.position[0] - from[0]).hypot(e.position[2] - from[1]) <= PORTAL_RANGE
        })
    }

    /// Put a living figure at `[x, z]` on the ground and drop its orders.
    pub fn teleport(&mut self, figure: EntityId, at: [f32; 2]) -> bool {
        if !self
            .entity(figure)
            .is_some_and(|e| e.class == EntityClass::Figure && e.alive)
        {
            return false;
        }
        self.order_stop(figure);
        let ground = self.height_at(at[0], at[1]);
        let Some(entity) = self.entity_mut(figure) else {
            return false;
        };
        entity.position = [at[0], ground.unwrap_or(entity.position[1]), at[1]];
        entity.ground = ground;
        entity.offset = 0.0;
        true
    }

    /// [`Command::UsePortal`]: walk to the portal and use it on arrival.
    pub(crate) fn order_portal(&mut self, figure: EntityId, portal: EntityId) {
        let Some(target) = self
            .entity(portal)
            .filter(|_| self.portal(portal).is_some())
            .map(|e| [e.position[0], e.position[2]])
        else {
            return;
        };
        self.order_goto(figure, target);
        self.travel.orders.insert(figure.0, portal.0);
    }

    /// An order that replaces what a figure does forgets its portal.
    pub(crate) fn forget_portal_order(&mut self, command: &Command) {
        if let Command::Goto { entity, .. }
        | Command::Attack { entity, .. }
        | Command::Stop { entity } = command
        {
            self.travel.orders.remove(&entity.0);
        }
    }

    /// The waiting portal orders: the figures that reached their portal use it.
    pub(crate) fn step_portal_orders(&mut self) {
        let orders: Vec<(u32, u32)> = self.travel.orders.iter().map(|(f, p)| (*f, *p)).collect();
        for (figure, portal) in orders {
            match self.use_portal(EntityId(figure), EntityId(portal)) {
                Err(PortalRefusal::TooFar) => {}
                _ => {
                    self.travel.orders.remove(&figure);
                }
            }
        }
    }
}

impl TravelState {
    pub(crate) fn write(&self, w: &mut Writer) {
        w.put(self);
    }

    /// Read a state that fits this map's portals.
    pub(crate) fn read_for(&self, r: &mut Reader<'_>) -> Result<Self, CodecError> {
        let state: Self = r.get()?;
        if !state.counters.keys().eq(self.counters.keys()) {
            return Err(CodecError::Invalid("portal counters of another map"));
        }
        Ok(state)
    }

    pub(crate) fn words(&self) -> Vec<u8> {
        let mut w = Writer::new();
        Codec::put(self, &mut w);
        w.finish()
    }
}
