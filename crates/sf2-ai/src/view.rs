// SPDX-License-Identifier: GPL-3.0-or-later
//! The seat's view of the world (`SF2-AI-VIEW`): the trait a computer player reads the world
//! through, its implementation for [`sf2_game::World`], and the memory of what it saw.
//!
//! The engine's clan keeps its world view in the registry refresh (`0x00A3CCD0`) and its four
//! listener sub-objects; what that refresh reads was not decompiled, so the port states the seam
//! itself: the seat sees its own entities, its goods, its population counters, its queues, its
//! deposits, and everything its sight shows. Until `sf2-game` keeps a fog grid, [`ClanView::visible`]
//! answers `true` for every entity - the recorded deviation, not a cheat lane.

use std::collections::BTreeMap;

use sf2_game::{Deposit, EntityClass, EntityId, Population, UnitRef, World};

use crate::clan::Clan;

/// One entity as a seat sees it: what the AI steps read, never the whole world record.
#[derive(Debug, Clone, PartialEq)]
pub struct SeenEntity {
    /// Its number.
    pub id: EntityId,
    /// The chunk it came from.
    pub class: EntityClass,
    /// The class's own type word (an object's `kind`, a building's id, a figure's unit id).
    pub kind: u32,
    /// A figure's unit record, `None` for everything else.
    pub unit: Option<UnitRef>,
    /// Its ground position, `[x, z]` in world units.
    pub position: [f32; 2],
    /// Whether it is still in the world.
    pub alive: bool,
    /// The player that owns it; `None` for objects, portals and unowned teams.
    pub owner: Option<String>,
    /// Whether a building is finished (false for everything else and for a site).
    pub complete: bool,
}

impl SeenEntity {
    /// Whether this is a living unit of a player.
    #[must_use]
    pub fn is_figure(&self) -> bool {
        self.alive && self.class == EntityClass::Figure
    }

    /// Whether this is a finished building of a player.
    #[must_use]
    pub fn is_building(&self) -> bool {
        self.alive && self.class == EntityClass::Building && self.complete
    }
}

/// The read-only window a computer player looks through (`SF2-AI-VIEW`).
///
/// Every method answers from the world as it stands at the tick boundary; nothing here writes.
/// A seat acts by returning [`sf2_game::Command`]s, which the caller pushes onto the world.
pub trait ClanView {
    /// The world tick.
    fn tick(&self) -> u64;

    /// The map's size in cells, `(width, height)`.
    fn map_size(&self) -> (u32, u32);

    /// Every entity the world holds, ascending id, with its `alive` flag.
    fn entities(&self) -> Vec<SeenEntity>;

    /// A player's stock of one goods kind (`SF2-RTS-GOODS`).
    fn goods(&self, player: &str, kind: u8) -> i64;

    /// A player's population counters (`SF2-RTS-POP`).
    fn population(&self, player: &str) -> Population;

    /// The units waiting in a building's queue, head first.
    fn queued_units(&self, building: EntityId) -> Vec<u32>;

    /// The map's deposits (chunk 1003 resources with a 9015 row).
    fn deposits(&self) -> Vec<Deposit>;

    /// A living figure's or building's health; `None` where the world keeps none.
    fn health(&self, _id: EntityId) -> Option<f32> {
        None
    }

    /// May a thing be attacked: any figure, and a building that has health (`SF2-RULES-G-BUILDINGHP`)?
    fn targetable(&self, _id: EntityId) -> bool {
        true
    }

    /// Whether a figure is fighting now.
    fn fighting(&self, _id: EntityId) -> bool {
        false
    }

    /// Whether a figure is on a walk it was ordered to (its path may still be searched).
    fn walking(&self, _id: EntityId) -> bool {
        false
    }

    /// The point to walk to for a place: the place itself, or the nearest walkable one when it
    /// is blocked (a building's centre).
    fn walkable_near(&self, at: [f32; 2]) -> [f32; 2] {
        at
    }

    /// The upgrade ids a building has finished (`SF2-RTS-UPGRADE`).
    fn upgrades_done(&self, _building: EntityId) -> Vec<u16> {
        Vec::new()
    }

    /// The work put into a site, in milliseconds; `None` for anything but a site.
    fn construction_progress(&self, _building: EntityId) -> Option<u32> {
        None
    }

    /// May `player` put a building of `footprint` at `at` (`SF2-RTS-PLACE`)?
    fn site_ok(&self, _player: &str, _at: [f32; 2], _footprint: (f32, f32)) -> bool {
        true
    }

    /// The map's extent in world units, `[x, z]`: a terrain cell spans 1.4 (`SF2-MAP-WORLD`).
    fn extent(&self) -> [f32; 2] {
        let (width, height) = self.map_size();
        let cell = 2.0 * sf2_game::placement::NODE;
        [width as f32 * cell, height as f32 * cell]
    }

    /// Is walk node `(x, z)` one no figure can stand on? The influence maps sample it.
    fn node_blocked(&self, _x: u32, _z: u32) -> bool {
        false
    }

    /// Is the owner of entity `id` an enemy of `player`?
    fn hostile(&self, _player: &str, _id: EntityId) -> bool {
        false
    }

    /// The sight hook: may the seat see an entity? Until the world keeps a fog grid the answer is
    /// `true` for everything (the recorded deviation of SF2-AI-VIEW).
    fn visible(&self, _player: &str, _id: EntityId) -> bool {
        true
    }

    /// A player's own living entities, ascending id - `visible` is irrelevant for these.
    fn own_entities(&self, player: &str) -> Vec<SeenEntity> {
        self.entities()
            .into_iter()
            .filter(|entity| entity.alive && entity.owner.as_deref() == Some(player))
            .collect()
    }

    /// The clan state the world keeps for a player (`SF2-AI-CLAN`), `None` when no script has
    /// created one yet.
    fn clan(&self, _player: &str) -> Option<Clan> {
        None
    }

    /// Write a clan state back (the seat's tick changes it in place). The default does nothing:
    /// a view that keeps no clan state cannot run a seat.
    fn set_clan(&mut self, _player: &str, _clan: Clan) {}
}

impl ClanView for World {
    fn tick(&self) -> u64 {
        World::tick(self)
    }

    fn map_size(&self) -> (u32, u32) {
        (World::width(self), World::height(self))
    }

    fn entities(&self) -> Vec<SeenEntity> {
        World::entities(self)
            .iter()
            .map(|entity| SeenEntity {
                id: entity.id,
                class: entity.class,
                kind: entity.kind,
                unit: entity.unit,
                position: [entity.position[0], entity.position[2]],
                alive: entity.alive,
                owner: entity.owner.clone(),
                complete: entity.class == EntityClass::Building
                    && World::building_complete(self, entity.id),
            })
            .collect()
    }

    fn goods(&self, player: &str, kind: u8) -> i64 {
        World::goods(self, player, kind)
    }

    fn population(&self, player: &str) -> Population {
        World::population(self, player)
    }

    fn queued_units(&self, building: EntityId) -> Vec<u32> {
        World::queued_units(self, building)
    }

    fn deposits(&self) -> Vec<Deposit> {
        World::deposits(self).to_vec()
    }

    fn health(&self, id: EntityId) -> Option<f32> {
        World::building_health(self, id)
            .map(|(health, _)| health)
            .or_else(|| World::entity(self, id).and_then(|e| e.stats.as_ref().map(|s| s.health)))
    }

    fn targetable(&self, id: EntityId) -> bool {
        World::entity(self, id).is_some_and(|e| {
            e.class != EntityClass::Building || World::building_health(self, id).is_some()
        })
    }

    fn fighting(&self, id: EntityId) -> bool {
        World::is_fighting(self, id)
    }

    fn walking(&self, id: EntityId) -> bool {
        World::running_job(self, id) == Some(sf2_game::JobKind::Goto)
    }

    fn walkable_near(&self, at: [f32; 2]) -> [f32; 2] {
        let free = |p: [f32; 2]| {
            let node = |v: f32| (v >= 0.0).then(|| (v / sf2_game::placement::NODE) as u32);
            node(p[0])
                .zip(node(p[1]))
                .is_some_and(|(x, z)| self.nodes().state(x, z) == Some(sf2_game::NODE_FREE))
        };
        if free(at) {
            return at;
        }
        for ring in 1u16..=24 {
            let radius = f32::from(ring);
            for k in 0u16..16 {
                let angle = f32::from(k) * std::f32::consts::TAU / 16.0;
                let p = [at[0] + radius * angle.cos(), at[1] + radius * angle.sin()];
                if free(p) {
                    return p;
                }
            }
        }
        at
    }

    fn upgrades_done(&self, building: EntityId) -> Vec<u16> {
        World::upgrades_done(self, building)
    }

    fn construction_progress(&self, building: EntityId) -> Option<u32> {
        World::construction_progress(self, building).map(|(done, _)| done)
    }

    fn node_blocked(&self, x: u32, z: u32) -> bool {
        self.nodes()
            .state(x, z)
            .is_none_or(|state| state == sf2_game::NODE_BLOCKED)
    }

    fn hostile(&self, player: &str, id: EntityId) -> bool {
        let theirs = World::entity(self, id).and_then(|entity| entity.team);
        match (World::player_team(self, player), theirs) {
            (Some(ours), Some(theirs)) => {
                self.team_grid().relation(ours, theirs) == sf2_game::Relation::Hostile
            }
            _ => false,
        }
    }

    fn site_ok(&self, player: &str, at: [f32; 2], footprint: (f32, f32)) -> bool {
        // A site a builder can stand beside: the nodes around its footprint are walkable.
        let reach = [footprint.0 / 2.0 + 1.0, footprint.1 / 2.0 + 1.0];
        let walkable = [
            [reach[0], 0.0],
            [-reach[0], 0.0],
            [0.0, reach[1]],
            [0.0, -reach[1]],
        ]
        .iter()
        .all(|o| {
            let node = |v: f32| (v >= 0.0).then(|| (v / sf2_game::placement::NODE) as u32);
            node(at[0] + o[0])
                .zip(node(at[1] + o[1]))
                .is_some_and(|(x, z)| self.nodes().state(x, z) == Some(sf2_game::NODE_FREE))
        });
        walkable && World::site_refusal(self, player, at, footprint).is_none()
    }

    fn clan(&self, player: &str) -> Option<Clan> {
        World::clan_state(self, player).cloned()
    }

    fn set_clan(&mut self, player: &str, clan: Clan) {
        World::set_clan_state(self, player, clan);
    }
}

/// What a seat remembers of the world between its decisions: the last seen snapshot of every
/// entity its sight allowed, and the tick it looked.
///
/// The memory is cumulative: an entity that leaves the sight keeps its last seen record (with the
/// `alive` flag as it was then) until the next observation overwrites it. That is what lets a
/// later step reason about a building it saw once (SF2-AI-VIEW).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Memory {
    seen: BTreeMap<u32, SeenEntity>,
    observed_at: Option<u64>,
}

impl Memory {
    /// No memory yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Look: record every entity the seat may see and the tick of the look.
    pub fn observe(&mut self, view: &dyn ClanView, player: &str) {
        for entity in view.entities() {
            if view.visible(player, entity.id) {
                self.seen.insert(entity.id.0, entity);
            }
        }
        self.observed_at = Some(view.tick());
    }

    /// The tick of the last look.
    #[must_use]
    pub fn observed_at(&self) -> Option<u64> {
        self.observed_at
    }

    /// One remembered entity.
    #[must_use]
    pub fn get(&self, id: EntityId) -> Option<&SeenEntity> {
        self.seen.get(&id.0)
    }

    /// Everything remembered, ascending id.
    pub fn entities(&self) -> impl Iterator<Item = &SeenEntity> + '_ {
        self.seen.values()
    }

    /// The remembered living entities of one player.
    pub fn own<'a>(&'a self, player: &'a str) -> impl Iterator<Item = &'a SeenEntity> + 'a {
        self.seen
            .values()
            .filter(move |entity| entity.alive && entity.owner.as_deref() == Some(player))
    }

    /// How many entities are remembered.
    #[must_use]
    pub fn len(&self) -> usize {
        self.seen.len()
    }

    /// Whether the seat has seen nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }
}
