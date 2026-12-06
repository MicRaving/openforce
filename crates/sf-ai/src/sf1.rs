// SPDX-License-Identifier: GPL-3.0-or-later
//! SpellForce 1's side of the seam: [`AiWorld`] for [`sf_game::World`], and the sight pass of
//! [`SeatSight`]. The bodies are the ones that used to stand in `observe.rs` and `lib.rs`,
//! moved unchanged.

use std::collections::BTreeMap;

use sf_game::buildings::engine_distance;
use sf_game::figure::figure_flags;
use sf_game::fog::{self, Observer};
use sf_game::rng::GameRng;
use sf_game::rts::goods::side_of_race;
use sf_game::rts::objects::Deposit;
use sf_game::rts::Resource;
use sf_game::{Cell, Figure, MapGrid, World};

use crate::building_roles::BuildingRoles;
use crate::obs::{
    DepositView, Knowledge, Memory, MonumentView, Observation, Role, SeatSight, SpellOption,
    Structure, Unit,
};
use crate::world::AiWorld;

impl SeatSight {
    /// The seat's view now: the world's own fog grid of the seat (`World::visibility`, FOG-01,
    /// the grid the player's minimap and screen show), when the world tracks the seat
    /// ([`crate::Skirmish::start`] switches it on). A world that does not track it gets the same
    /// rule run here, so a seat never sees more than its fog.
    pub fn update(&mut self, world: &World, owner: u16) {
        if world.visibility.is_enabled() {
            if let Some(fog) = world.visibility.seat(owner) {
                self.fog.clone_from(fog);
                return;
            }
        }
        self.own_pass(world, owner);
    }

    /// One sight pass of the seat's own: its live figures look with their race's day/night
    /// range and its buildings with 20 cells (FOG-01, the rule `sf_game::visibility` runs).
    fn own_pass(&mut self, world: &World, owner: u16) {
        let light = world.daylight();
        let mut observers = Vec::new();
        for (_, f) in world.figures() {
            if f.is_free() || f.owner != owner || f.has_flag(figure_flags::DEAD) {
                continue;
            }
            let range = world
                .battle
                .as_ref()
                .map_or(12, |r| u16::from(r.vis_range(f.race, light)).max(4));
            observers.push(Observer {
                cell: f.cell,
                range,
                eye: fog::EYE_FIGURE,
            });
        }
        for (index, b) in world.buildings.iter() {
            // A ruin in its sink window is no observer (the engine's building scans skip a
            // 0-life record, RTS-01-105).
            if b.owner == owner && !world.building_fallen(index) {
                observers.push(Observer {
                    cell: b.cell,
                    range: fog::BUILDING_RANGE,
                    eye: fog::EYE_BUILDING,
                });
            }
        }
        for r in world.rts.records.values() {
            if r.owner == owner && r.health > 0 {
                observers.push(Observer {
                    cell: r.cell,
                    range: fog::BUILDING_RANGE,
                    eye: fog::EYE_BUILDING,
                });
            }
        }
        self.fog.update(&world.grid, &observers);
    }
}

fn unit_of(world: &World, index: u16, f: &Figure, me: Option<&Figure>) -> Unit {
    let role = if f.owner != 0 && world.avatar_of(f.owner) == Some(index) {
        Role::Avatar
    } else if f.job.task == sf_game::heroes::KIND_HERO {
        Role::Hero
    } else if f.owner == 0 {
        Role::Creature
    } else if world.is_worker(index) {
        Role::Worker
    } else {
        Role::Soldier
    };
    let hostile = me.is_some_and(|m| world.enemies(m, f));
    Unit {
        index,
        cell: f.cell,
        owner: f.owner,
        race: f.race,
        unit_id: f.unit_id,
        level: f.level,
        life: f.stats.life.current(),
        life_max: f.stats.life.max(),
        mana: f.stats.mana.current(),
        mana_max: f.stats.mana.max(),
        role,
        ranged: f.shoots,
        reach: f.range_max.max(1),
        idle: matches!(f.job.id.0, 1 | 42 | 106 | 140),
        job: f.job.id.0,
        building: f.building,
        gathering: sf_game::rts::workers::gathering(f.job.id),
        gathers: sf_game::rts::workers::Chain::of_job(f.job.id).map(|c| c.resource),
        deposit: 0,
        hostile,
        damage: {
            let w = if f.shoots { &f.ranged } else { &f.melee };
            let mean = (u32::from(w.min_damage) + u32::from(w.max_damage)) / 2;
            (mean * u32::from(w.speed.max(50)) / 100).max(1)
        },
    }
}

fn live(f: &Figure) -> bool {
    !f.is_free() && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
}

/// The 8 x 8 tile of a cell: the grain of the engine's per-clan influence layer
/// (`0x0071ACE0` reads `tile_y * 0x80 + tile_x`).
fn tile(cell: Cell) -> (u16, u16) {
    (cell.x / 8, cell.y / 8)
}

impl AiWorld for World {
    fn observe<'a>(
        &'a self,
        owner: u16,
        race: u8,
        home: Cell,
        sight: &'a mut SeatSight,
        memory: &'a mut Memory,
        knowledge: Knowledge,
    ) -> Observation<'a> {
        let world = self;
        sight.update(world, owner);
        let tick = world.tick;
        let sight_ro: &SeatSight = sight;
        // The figure the seat judges hostility with: its avatar, else any of its figures.
        let me = world
            .avatar_of(owner)
            .and_then(|i| world.figure(i))
            .filter(|f| live(f))
            .or_else(|| {
                world
                    .figures()
                    .map(|(_, f)| f)
                    .find(|f| f.owner == owner && live(f))
            });
        let mut own = Vec::new();
        let mut enemies = Vec::new();
        let mut others = Vec::new();
        for (i, f) in world.figures() {
            if !live(f) {
                continue;
            }
            if f.owner == owner {
                let mut u = unit_of(world, i, f, me);
                // The deposit an own gatherer walks to or works (the seat gave the order, r68).
                // Only on the walk to it and at work: the take clears the engine's mark, and a
                // carrier's stored target is its last tree, free for others (RTS-01, 0x006EF1B0).
                if sf_game::rts::workers::Chain::of_job(f.job.id)
                    .is_some_and(|c| f.job.id == c.walk || f.job.id == c.work)
                {
                    u.deposit = world.rts.workers.get(&i).map_or(0, |d| d.target);
                }
                own.push(u);
            } else if sight_ro.sees(f.cell) && world.figure_visible_to(owner, i) {
                let u = unit_of(world, i, f, me);
                if u.hostile {
                    if u.owner != 0 {
                        memory.enemy_seen.insert(u.owner, (u.cell, tick));
                        memory
                            .enemy_trail
                            .retain(|(o, c, _)| *o != u.owner || engine_distance(*c, u.cell) > 8);
                        memory.enemy_trail.push((u.owner, u.cell, tick));
                        if memory.enemy_trail.len() > 64 {
                            memory.enemy_trail.remove(0);
                        }
                    }
                    enemies.push(u);
                } else {
                    others.push(u);
                }
            }
        }
        memory
            .creatures
            .retain(|c| !sight_ro.sees(c.cell) && enemies.iter().all(|e| e.index != c.index));
        // A place re-seen without the enemy is forgotten: the engine's influence layer counts a
        // clan's *live* figures per 8 x 8 tile (0x0071AE80 raises, 0x0071A850 lowers), so a tile
        // holding no enemy now holds nothing. Applied to the sightings and the trail: a stale
        // sighting would otherwise keep naming the same empty tile as the army's influence peak
        // (AI-02-11 round 9, H14).
        let no_longer_there = |owner: u16, cell: Cell| -> bool {
            sight_ro.sees(cell)
                && !enemies
                    .iter()
                    .any(|e| e.owner == owner && tile(e.cell) == tile(cell))
        };
        memory
            .enemy_seen
            .retain(|owner, (cell, _)| !no_longer_there(*owner, *cell));
        memory
            .enemy_trail
            .retain(|(owner, cell, _)| !no_longer_there(*owner, *cell));
        for e in enemies.iter().filter(|e| e.owner == 0) {
            if memory.creatures.len() < 400 {
                memory.creatures.push(e.clone());
            }
        }
        let mut armies: BTreeMap<u16, u32> = BTreeMap::new();
        for e in enemies
            .iter()
            .filter(|e| e.owner != 0 && e.role != Role::Worker)
        {
            // An avatar counts half: one figure, which an army's focus brings down.
            let s = if e.role == Role::Avatar {
                e.strength() / 2
            } else {
                e.strength()
            };
            *armies.entry(e.owner).or_default() += s;
        }
        for (o, s) in armies {
            let e = memory.enemy_army.entry(o).or_insert((0, tick));
            let decayed = e.0 >> (tick.saturating_sub(e.1) / 3000).min(8);
            if s >= decayed {
                *e = (s, tick);
            }
        }
        // Buildings: own in full, the others' remembered when seen (the index is the record's).
        // A ruin in its sink window is nobody's building (RTS-01-105): the record keeps its
        // owner until the teardown, but no scan takes it.
        let mut buildings = Vec::new();
        for (index, r) in &world.rts.records {
            if r.health == 0 {
                continue;
            }
            let s = Structure {
                index: *index,
                owner: r.owner,
                kind: r.kind,
                cell: r.cell,
                complete: r.is_complete(),
                health: r.health,
                life_max: r.life_max,
                workers: r.workers,
                max_workers: r.max_workers,
                seen: tick,
            };
            if r.owner == owner {
                buildings.push(s);
            } else if sight_ro.sees(r.cell) {
                memory.buildings.insert(*index, s);
            }
        }
        // A remembered building that is seen gone is forgotten.
        memory
            .buildings
            .retain(|i, b| world.rts.records.contains_key(i) || !sight_ro.sees(b.cell));
        for m in world.rts.monuments.values() {
            let mine = m.owner == owner;
            if mine || sight_ro.sees(m.cell) {
                memory.monuments.insert(
                    m.object,
                    MonumentView {
                        object: m.object,
                        kind: m.kind,
                        cell: m.cell,
                        owner: m.owner,
                        race: world.monument_slot_race(m),
                        bindstone: m.is_bindstone(),
                        hero: world.monument_slot_race(m).is_none() && !m.is_bindstone(),
                        queue: if mine { m.queue.len() } else { 0 },
                        seen: tick,
                    },
                );
            } else if let Some(v) = memory.monuments.get_mut(&m.object) {
                // Lost since: the seat no longer knows who holds it, only who held it.
                if v.owner == owner {
                    v.owner = m.owner;
                }
            }
        }
        for (id, o) in &world.rts.objects.resources {
            let Some(deposit) = Deposit::of_type(o.kind) else {
                continue;
            };
            if sight_ro.sees(o.cell) {
                memory.deposits.insert(
                    *id,
                    DepositView {
                        id: *id,
                        deposit,
                        resource: Resource::of_type(o.kind),
                        cell: o.cell,
                        amount: o.amount,
                        reserved: world.rts.reserved.contains(id),
                        seen: tick,
                    },
                );
            }
        }
        memory
            .deposits
            .retain(|id, d| world.rts.objects.resources.contains_key(id) || !sight_ro.sees(d.cell));
        // The faithful mode's one step past the fog (AI-01-17b): the enemy players' whole
        // presence, as the engine's per-clan influence layer holds it. Fair mode keeps the
        // seat's own fog alone (`presence` stays empty).
        let presence: Vec<Cell> = if knowledge == Knowledge::Faithful {
            world
                .figures()
                .map(|(_, f)| f)
                .filter(|f| live(f) && f.owner != 0 && f.owner != owner)
                .filter(|f| me.is_some_and(|m| world.enemies(m, f)))
                .map(|f| f.cell)
                .collect()
        } else {
            Vec::new()
        };
        let side = side_of_race(race);
        let roles = BuildingRoles::for_race(world.rts.catalog.as_deref(), race);
        let mut stock = [0u32; 20];
        let s = world.rts.stocks.get(owner);
        for (good, slot) in stock.iter_mut().enumerate() {
            *slot = s.amount(side, u8::try_from(good).unwrap_or(0));
        }
        let memory_ro: &Memory = memory;
        // The teams (MP-02-01): the seat's view of the players' clan bytes - the world's
        // map (an owner not in it is its own clan) with the seen owners' ids filled in.
        let mut clans = world.player_clans.clone();
        clans.entry(owner).or_insert_with(|| world.clan_of(owner));
        for owner_seen in memory_ro.enemy_seen.keys().copied().collect::<Vec<_>>() {
            clans
                .entry(owner_seen)
                .or_insert_with(|| world.clan_of(owner_seen));
        }
        Observation {
            clans,
            owner,
            tick,
            race,
            side,
            map_size: world.grid.size(),
            home,
            stock,
            power: world.rts.power_of(owner).0,
            worker_cap: world.worker_cap_of(owner, race),
            worker_count: world.worker_count(owner, race),
            army_cap: world.army_cap_of(owner, side),
            army_count: world.army_count(owner, side),
            army_level: world.army_level_of(owner, side),
            army_level_limit: world.army_level_limit(owner, race),
            producers: [0u8, 1, 2].map(|c| world.producers(owner, race, c)),
            avatar_dead: world
                .avatar_of(owner)
                .and_then(|a| world.figure(a))
                .is_some_and(|f| f.has_flag(figure_flags::DEAD)),
            plans: world.building_plans(owner, race),
            unit_plans: world.unit_plans(owner, race),
            own,
            buildings,
            enemies,
            presence,
            knowledge,
            others,
            explored_cells: sight_ro.fog.explored_count(),
            hero_runes: {
                let board = world.heroes.board(owner);
                (0u8..)
                    .zip(board.heroes.iter())
                    .filter(|(slot, rune)| {
                        **rune != 0 && world.summoned_hero(owner, *slot).is_none()
                    })
                    .map(|(slot, _)| slot)
                    .collect()
            },
            catalog: world.rts.catalog.clone(),
            roles,
            memory: memory_ro,
            sight: sight_ro,
            world,
        }
    }

    fn grid(&self) -> &MapGrid {
        &self.grid
    }

    fn site_free(&self, kind: u8, cell: Cell) -> bool {
        World::site_free(self, kind, cell, 0)
    }

    fn site_blocker(&self, kind: u8, cell: Cell) -> Option<&'static str> {
        World::site_blocker(self, kind, cell, 0)
    }

    fn can_afford_building(&self, owner: u16, kind: u8) -> bool {
        World::can_afford_building(self, owner, kind).is_ok()
    }

    fn requirement_met(&self, owner: u16, kind: u8) -> bool {
        !matches!(
            World::can_afford_building(self, owner, kind),
            Err(sf_game::rts::PlaceError::MissingBuilding
                | sf_game::rts::PlaceError::UnknownBuilding)
        )
    }

    fn claim_spot(&self, avatar: u16, object: u16) -> Option<Cell> {
        World::claim_spot(self, avatar, object)
    }

    fn spells_of(&self, caster: u16) -> Vec<SpellOption> {
        let mut out = Vec::new();
        for spell in self.combat_spells(caster) {
            let Some(row) = self.handlers.spells.row(spell) else {
                continue;
            };
            out.push(SpellOption {
                spell,
                offensive: row.relation == sf_game::spells::relation::ENEMY,
                heal: matches!(row.line, 2 | 45 | 144 | 166),
                range: row.max_range,
                position: sf_game::spells::is_position_spell(row),
            });
        }
        out
    }

    fn figure_place(&self, index: u16) -> Option<(u16, Cell)> {
        self.figure(index).map(|f| (f.owner, f.cell))
    }

    fn can_cast(&self, caster: u16, spell: u16, target: u16) -> bool {
        World::can_cast(self, caster, spell, target).is_ok()
    }

    fn apply(&mut self, owner: u16, command: &crate::Command) -> bool {
        crate::command::apply(self, owner, command)
    }

    fn tick(&self) -> u64 {
        self.tick
    }

    fn map_size(&self) -> u16 {
        self.grid.size()
    }

    fn free_raid(&self) -> sf_game::ai::FreeGameRaid {
        self.ai.script.free_raid()
    }

    fn avatar_of(&self, owner: u16) -> Option<u16> {
        World::avatar_of(self, owner)
    }

    fn set_stream(&mut self, rng: GameRng) {
        self.rng = rng;
    }

    fn draw(&mut self) -> u16 {
        self.rng.draw(u16::MAX)
    }

    fn watch_seats(&mut self, owners: &[u16]) {
        let side = self.grid.size();
        self.visibility.enable(owners, side);
    }
}
