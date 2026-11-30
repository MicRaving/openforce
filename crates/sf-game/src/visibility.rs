// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-seat fog of war as deterministic sim state (FOG-01, task G2).
//!
//! [`crate::fog::FogOfWar`] holds one seat's grid and the original's sight rule; this module owns
//! one grid per tracked seat inside [`crate::world::World`] and refreshes them on the fixed tick,
//! so the renderer, the UI and the computer player all read the same thing.
//!
//! # Query API (all on `World`, deterministic, none mutates)
//!
//! * [`World::visible_to`]`(seat, cell)`: inside a sight of the seat now;
//! * [`World::explored_by`]`(seat, cell)`: seen at least once (visible counts);
//! * [`World::fog_state`]`(seat, cell)`: the three-state [`FogState`];
//! * [`World::figure_visible_to`]`(seat, index)`;
//! * [`World::visible_figures`]`(seat)`: indices of the live figures the seat may see (its own,
//!   and any other on a visible cell that is not hidden from enemies), in index order;
//! * [`World::visible_buildings`]`(seat)`: the seat's own buildings plus those on explored cells.
//!
//! A seat is a player number (`Figure::owner`). While fog is off (the default) or the seat is not
//! tracked, every query answers "visible": the engine shows everything when the fog is switched
//! off (`0x0089913F`, `+0x28 == 0`). Switch on with [`Visibility::enable`] (`world.visibility`).
//!
//! # Update
//!
//! Every [`FOG_PERIOD`] ticks (after the figure jobs) each tracked seat demotes `Visible` to
//! `Explored`, then its living figures (range from the race's day/night sight blended by the
//! daylight, eye +175) and buildings (range 20, eye +300) run the sight test of `fog.rs` in index
//! order. Scripted reveals ([`Visibility::reveal`]) mark cells explored.

use std::collections::BTreeMap;

use crate::figure::{figure_flags, Cell};
use crate::fog::{self, FogOfWar, FogState, Observer};
use crate::world::World;

/// Ticks between two passes. The engine time-slices the map in eighths; the port refreshes
/// whole, every 5 ticks (the cadence the UI used before the fog became sim state).
pub const FOG_PERIOD: u64 = 5;
/// The sight of a race the table does not know.
const DEFAULT_SIGHT: u16 = 8;
/// Spell line 10 (`sql_spellline.lua`: "Fog"): a figure it is on sees three cells at most
/// (0x006FE2F4 -> 0x006FE4EA(fig, 10), the range capped by 0x00704F50 = min).
pub const SPELL_LINE_FOG: u16 = 10;
/// Spell line 11 (`sql_spellline.lua`: "Illuminate"): a figure it is on blends its sight at the
/// full-day light (0x006FE2F4 -> 0x006FE4EA(fig, 0xB), `0x0072A980` = `CGdSpell::GetSpellLine`).
pub const SPELL_LINE_ILLUMINATE: u16 = 11;
/// The six siege units (`0x006B34D0`: the unit word read from the record's +0x28 at runtime, the
/// save layout's +38 = `Figure::unit_id`): their sight is blended at the **full-day** light
/// (0x006FE2F4: the word passes before the race's day/night blend), so they see the day range by
/// night too.
const SIEGE_UNITS: [u16; 6] = [0x8BC, 0x8BE, 0x8BF, 0x8C4, 0x8C5, 0x8C9];

/// The light a figure's sight range is blended at (0x006FE2F4): the clock's daylight, or the
/// full-day value for a siege unit (`0x006B34D0`) or a figure under the line Illuminate
/// (`0x006FE4EA(fig, 0xB)`).
fn sight_light(siege: bool, illuminate: bool, daylight: u16) -> u16 {
    if siege || illuminate {
        256
    } else {
        daylight
    }
}
/// Chunk-2050 `Flags` bit of an object type whose cell never fades (FOG-01, `0x0066CBB0`).
const KEEPS_LIT: u8 = 0x80;

/// The fog grids of the tracked seats.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Visibility {
    seats: BTreeMap<u16, FogOfWar>,
    enabled: bool,
    /// The LAN decay mode every seat's grid runs (`0x0089A3B1`, NET-03): set once at a LAN
    /// world's build, before the first pass; a seat enabled later takes it too.
    lan: bool,
    /// Bumped whenever any grid changes, so a reader can cache.
    revision: u64,
}

impl crate::sync::SyncHash for Visibility {
    fn sync_hash(&self, h: &mut crate::sync::SyncHasher) {
        let Visibility {
            seats,
            enabled,
            lan,
            // A change counter the renderer's fog cache compares; the app's own reveals bump it.
            revision: _revision,
        } = self;
        h.bool(*enabled);
        h.bool(*lan);
        h.len(seats.len());
        for (seat, fog) in seats {
            h.u16(*seat);
            fog.sync_hash(h);
        }
    }
}

impl Visibility {
    /// Track these seats (unexplored unless a grid exists already) and switch fog on.
    pub fn enable(&mut self, seats: &[u16], side: u16) {
        self.enabled = true;
        let lan = self.lan;
        for &s in seats {
            self.seats.entry(s).or_insert_with(|| {
                let mut fog = FogOfWar::new(side);
                fog.set_lan_mode(lan);
                fog
            });
        }
        self.revision += 1;
    }

    /// Switch the LAN decay mode on every seat's grid (`0x0089A3B1`: the timer `+0x18` from
    /// `0x96` to `0x1E`) and on the grids enabled later. NET-03.
    pub fn set_lan_mode(&mut self, on: bool) {
        self.lan = on;
        for fog in self.seats.values_mut() {
            fog.set_lan_mode(on);
        }
        self.revision += 1;
    }

    /// Whether the grids run the LAN decay mode.
    pub fn lan_mode(&self) -> bool {
        self.lan
    }

    /// Replace a seat's grid (a loaded save) and track it.
    pub fn set_seat(&mut self, seat: u16, fog: FogOfWar) {
        self.enabled = true;
        let mut fog = fog;
        fog.set_lan_mode(self.lan);
        self.seats.insert(seat, fog);
        self.revision += 1;
    }

    /// Switch fog off: every query answers visible again. Grids are kept.
    pub fn disable(&mut self) {
        self.enabled = false;
        self.revision += 1;
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// The grid of a tracked seat.
    pub fn seat(&self, seat: u16) -> Option<&FogOfWar> {
        self.seats.get(&seat)
    }

    /// The tracked seats, ascending.
    pub fn seats(&self) -> impl Iterator<Item = u16> + '_ {
        self.seats.keys().copied()
    }

    /// Changes whenever a pass or a reveal altered a grid.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Uncover the whole map for a seat (a map that starts uncovered, captures).
    pub fn reveal_all(&mut self, seat: u16) {
        if let Some(f) = self.seats.get_mut(&seat) {
            f.reveal_all();
            self.revision += 1;
        }
    }

    /// A scripted reveal (`RevealUnExplored`, `0x1F9C`): cells within `range` become explored.
    pub fn reveal(&mut self, seat: u16, grid: &crate::map::MapGrid, cell: Cell, range: u16) {
        if let Some(f) = self.seats.get_mut(&seat) {
            f.reveal(grid, cell, range);
            self.revision += 1;
        }
    }
}

impl World {
    /// Switch the fog's LAN decay mode (`0x0089A3B1`, NET-03): a network game's world fades
    /// cells after the LAN timer (`0x1E` periods) instead of the single player's `0x96`. Called
    /// once by the app at a session's build, on every peer, before the first fog pass; a single
    /// game keeps the long timer. Sim state: the flag is hashed in the `visibility` part.
    pub fn set_lan_mode(&mut self, on: bool) {
        self.visibility.set_lan_mode(on);
    }

    /// The state of a cell for a seat; `Visible` while fog is off or the seat is untracked.
    pub fn fog_state(&self, seat: u16, cell: Cell) -> FogState {
        if !self.visibility.enabled {
            return FogState::Visible;
        }
        match self.visibility.seats.get(&seat) {
            Some(f) => f.state(cell.x, cell.y),
            None => FogState::Visible,
        }
    }

    /// Does the seat see this cell now?
    pub fn visible_to(&self, seat: u16, cell: Cell) -> bool {
        self.fog_state(seat, cell) == FogState::Visible
    }

    /// Has the seat seen this cell, now or before?
    pub fn explored_by(&self, seat: u16, cell: Cell) -> bool {
        self.fog_state(seat, cell) != FogState::Unexplored
    }

    /// May the seat see this figure: its own, or one on a visible cell that is not hidden from
    /// enemies (invisible, feigning).
    pub fn figure_visible_to(&self, seat: u16, index: u16) -> bool {
        let Some(f) = self.figure(index) else {
            return false;
        };
        if f.is_free() {
            return false;
        }
        if f.owner == seat {
            return true;
        }
        self.visible_to(seat, f.cell) && !self.hidden_from_enemies(index)
    }

    /// The live figures the seat may see, in index order.
    pub fn visible_figures(&self, seat: u16) -> Vec<u16> {
        self.figures()
            .filter(|(i, f)| !f.is_free() && self.figure_visible_to(seat, *i))
            .map(|(i, _)| i)
            .collect()
    }

    /// The buildings the seat may see: its own, and those on explored cells.
    pub fn visible_buildings(&self, seat: u16) -> Vec<u16> {
        self.buildings
            .iter()
            .filter(|(_, b)| b.owner == seat || self.explored_by(seat, b.cell))
            .map(|(i, _)| i)
            .collect()
    }

    /// One fog pass when due (called from [`World::step`]).
    pub(crate) fn fog_pass(&mut self) {
        if !self.visibility.enabled || !self.tick.is_multiple_of(FOG_PERIOD) {
            return;
        }
        let light = self.daylight();
        let decay_period = self.rules.decay_period_ticks;
        let seats: Vec<u16> = self.visibility.seats.keys().copied().collect();
        // The cells whose map object keeps them lit (chunk-2050 `Flags` bit 0x80, the record
        // flag 0x04 of `0x00899000`): they never fade.
        let kept: std::collections::BTreeSet<Cell> = match self.footprints.as_ref() {
            Some(catalog) => self
                .map_objects
                .iter()
                .filter(|o| {
                    catalog
                        .objects
                        .get(&o.kind)
                        .is_some_and(|s| s.flags & KEEPS_LIT != 0)
                })
                .map(|o| o.cell)
                .collect(),
            None => std::collections::BTreeSet::new(),
        };
        for seat in seats {
            let mut observers = Vec::new();
            for (index, f) in self.figures() {
                if f.is_free() || f.owner != seat {
                    continue;
                }
                // A figure that does not hold its cell (dead or reserved-only) is no observer -
                // except a corpse that still carries loot, which sees three cells (0x008986D4:
                // the slot test fails, the 0x200 flag passes -> FUN_0089a8cd(pos, 3, 0xAF)).
                if f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY) {
                    if f.has_flag(figure_flags::HAS_LOOT) {
                        observers.push(Observer {
                            cell: f.cell,
                            range: fog::CORPSE_RANGE,
                            eye: fog::EYE_FIGURE,
                        });
                    }
                    continue;
                }
                // The engine blends the sight at the full-day light for a siege unit (0x006B34D0)
                // or a figure whose active spell is the line **Illuminate** (line 11 of
                // sql_spellline.lua; 0x006FE4EA(fig, 0xB) -> 0x0072A980 = `CGdSpell::GetSpellLine`).
                let light = sight_light(
                    SIEGE_UNITS.contains(&f.unit_id),
                    self.has_spell_line(index, SPELL_LINE_ILLUMINATE),
                    light,
                );
                let mut range = match self.battle.as_ref() {
                    Some(rules) if rules.race(f.race).is_some() => {
                        u16::from(rules.vis_range(f.race, light))
                    }
                    _ => DEFAULT_SIGHT,
                };
                // The spell line **Fog** (10) caps the sight at three cells
                // (0x006FE4EA(fig, 10) -> 0x00704F50 = min).
                if self.has_spell_line(index, SPELL_LINE_FOG) {
                    range = range.min(fog::CORPSE_RANGE);
                }
                observers.push(Observer {
                    cell: f.cell,
                    range,
                    eye: fog::EYE_FIGURE,
                });
            }
            if seat != 0 {
                for (_, b) in self.buildings.iter() {
                    if b.owner == seat {
                        observers.push(Observer {
                            cell: b.cell,
                            range: fog::BUILDING_RANGE,
                            eye: fog::EYE_BUILDING,
                        });
                    }
                }
                // A claimed monument sees like an own building: the observer pass has a second
                // list after the buildings - the view's special slots whose power word (`+0xC`)
                // is not 0 - and it gives each range 20 and eye +300 (0x0089889C; the
                // building list is 0x0089850B). A stone battered to 0 power sees nothing
                // (O5-19, RTS-01-04).
                for m in self.rts.monuments.values() {
                    if m.owner == seat && m.power != 0 {
                        observers.push(Observer {
                            cell: m.cell,
                            range: fog::BUILDING_RANGE,
                            eye: fog::EYE_BUILDING,
                        });
                    }
                }
            }
            if let Some(f) = self.visibility.seats.get_mut(&seat) {
                let before = f.clone();
                f.update(&self.grid, &observers);
                f.decay(FOG_PERIOD as u32, decay_period, |x, y| {
                    kept.contains(&Cell::new(x, y))
                });
                if !f.same_view(&before) {
                    self.visibility.revision += 1;
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::figure::Figure;
    use crate::job::JobTable;
    use crate::map::MapGrid;

    fn world() -> World {
        World::new(MapGrid::flat(64), JobTable::from_millis(&[]))
    }

    fn put(w: &mut World, index: u16, owner: u16, x: u16, y: u16) {
        w.insert(
            index,
            Figure {
                owner,
                cell: Cell::new(x, y),
                ..Figure::default()
            },
        );
    }

    fn pass(w: &mut World) {
        w.tick += FOG_PERIOD;
        w.tick -= w.tick % FOG_PERIOD;
        w.fog_pass();
    }

    /// A world with one tracked seat, `row` as race 1 and the clock at a night tick that is also
    /// a fog period boundary (so `pass` keeps it).
    fn night_world(row: crate::battle::RaceBattle) -> World {
        let mut w = world();
        let side = w.grid.size();
        w.visibility.enable(&[1], side);
        w.set_battle_rules(crate::battle::BattleRules::from_rows(&[(1, row)], &[]));
        let mut tick = 0u64;
        while crate::daytime::daylight(tick, None) != 0 {
            tick += FOG_PERIOD;
        }
        w.tick = tick;
        w
    }

    #[test]
    fn fog_off_shows_everything() {
        let w = world();
        assert!(w.visible_to(1, Cell::new(3, 3)));
        assert!(w.explored_by(1, Cell::new(3, 3)));
    }

    #[test]
    fn a_tracked_seat_sees_only_around_its_figure() {
        let mut w = world();
        let side = w.grid.size();
        w.visibility.enable(&[1, 2], side);
        put(&mut w, 1, 1, 10, 10);
        put(&mut w, 2, 2, 50, 50);
        pass(&mut w);
        assert!(w.visible_to(1, Cell::new(12, 10)));
        assert!(!w.visible_to(1, Cell::new(50, 50)));
        assert!(w.visible_figures(1).contains(&1));
        assert!(!w.visible_figures(1).contains(&2));
        assert!(w.visible_figures(2).contains(&2));
        assert!(!w.explored_by(2, Cell::new(10, 10)));
    }

    /// O5-19: a claimed monument is an observer like an own building (range 20); an unclaimed
    /// one, another seat's, and one with no power see nothing for the seat.
    #[test]
    fn a_claimed_monument_lights_the_fog_like_an_own_building() {
        let mut w = world();
        let side = w.grid.size();
        w.visibility.enable(&[1, 2], side);
        let monument = |owner: u16, power: u16| crate::rts::monument::Monument {
            object: 1,
            kind: 0,
            cell: Cell::new(30, 30),
            angle: 0,
            owner,
            capacity: 0,
            timer: 0,
            exit: None,
            progress: 0,
            duration: 0,
            power,
            power_max: 100,
            queue: Default::default(),
        };
        w.rts.monuments.insert(1, monument(0, 100));
        pass(&mut w);
        assert!(!w.visible_to(1, Cell::new(40, 30)), "unclaimed: dark");
        w.rts.monuments.insert(1, monument(1, 100));
        pass(&mut w);
        assert!(
            w.visible_to(1, Cell::new(40, 30)),
            "claimed: seen within 20"
        );
        assert!(!w.visible_to(1, Cell::new(60, 30)), "and not beyond");
        assert!(
            !w.visible_to(2, Cell::new(40, 30)),
            "another seat sees nothing"
        );
        w.rts.monuments.insert(1, monument(1, 0));
        w.visibility.set_seat(1, FogOfWar::new(side));
        pass(&mut w);
        assert!(!w.visible_to(1, Cell::new(40, 30)), "power 0: no sight");
    }

    #[test]
    fn explored_cells_are_remembered() {
        let mut w = world();
        let side = w.grid.size();
        w.visibility.enable(&[1], side);
        put(&mut w, 1, 1, 10, 10);
        pass(&mut w);
        assert!(w.visible_to(1, Cell::new(11, 10)));
        w.figure_mut(1).unwrap().cell = Cell::new(40, 40);
        pass(&mut w);
        assert!(!w.visible_to(1, Cell::new(11, 10)));
        assert!(w.explored_by(1, Cell::new(11, 10)));
    }

    #[test]
    fn a_corpse_that_still_has_loot_sees_three_cells() {
        let mut w = world();
        let side = w.grid.size();
        w.visibility.enable(&[1], side);
        put(&mut w, 1, 1, 20, 20);
        w.figure_mut(1).unwrap().flags |= figure_flags::DEAD | figure_flags::HAS_LOOT;
        pass(&mut w);
        // The corpse is no ordinary observer, but the loot keeps three cells of sight
        // (0x008986D4: the slot test fails, the 0x200 flag passes -> range 3).
        assert!(w.visible_to(1, Cell::new(22, 20)));
        assert!(
            !w.visible_to(1, Cell::new(30, 20)),
            "a corpse sees three cells, not its race's range"
        );

        // Without loot it is no observer at all.
        let mut bare = world();
        bare.visibility.enable(&[1], side);
        put(&mut bare, 1, 1, 20, 20);
        bare.figure_mut(1).unwrap().flags |= figure_flags::DEAD;
        pass(&mut bare);
        assert!(!bare.visible_to(1, Cell::new(22, 20)));
    }

    #[test]
    fn a_siege_unit_sees_the_day_range_at_night() {
        use crate::battle::RaceBattle;
        // Input 0x006FE2F4: a siege unit's or an Illuminate figure's light passes the day/night
        // blend at full day.
        assert_eq!(sight_light(true, false, 0), 256);
        assert_eq!(sight_light(false, true, 40), 256);
        assert_eq!(sight_light(false, false, 40), 40);

        let row = RaceBattle {
            vis_day: 20,
            vis_night: 4,
            ..RaceBattle::default()
        };
        let mut w = night_world(row);
        // A plain figure (unit 0) and a siege unit (0x8BC), both race 1, far apart.
        w.insert(
            1,
            Figure {
                owner: 1,
                race: 1,
                cell: Cell::new(10, 10),
                ..Figure::default()
            },
        );
        w.insert(
            2,
            Figure {
                owner: 1,
                race: 1,
                unit_id: 0x8BC,
                cell: Cell::new(40, 40),
                ..Figure::default()
            },
        );
        pass(&mut w);
        // The plain figure sees its night range (4): `dx*dx < 4*4`, so three cells are in,
        // five are out.
        assert!(w.visible_to(1, Cell::new(13, 10)));
        assert!(!w.visible_to(1, Cell::new(15, 10)));
        // The siege unit sees its day range (20) even at night.
        assert!(w.visible_to(1, Cell::new(46, 40)));
    }

    #[test]
    fn the_illuminate_and_fog_lines_change_the_sight() {
        use crate::battle::RaceBattle;
        let row = RaceBattle {
            vis_day: 20,
            vis_night: 4,
            ..RaceBattle::default()
        };
        // Three figures, race 1, far apart, all at night (the race's night range is 4).
        let mut w = night_world(row);
        w.insert(
            1,
            Figure {
                owner: 1,
                race: 1,
                cell: Cell::new(10, 10),
                ..Figure::default()
            },
        );
        // Figure 2 is under the line Illuminate (11), figure 3 under Fog (10); both are far
        // enough from the other observers that only their own sight reaches the tested cells.
        w.insert(
            2,
            Figure {
                owner: 1,
                race: 1,
                cell: Cell::new(55, 10),
                ..Figure::default()
            },
        );
        w.insert(
            3,
            Figure {
                owner: 1,
                race: 1,
                cell: Cell::new(10, 50),
                ..Figure::default()
            },
        );
        w.handlers
            .spell_table
            .fixture_slot(2, 1, SPELL_LINE_ILLUMINATE);
        w.handlers.spell_table.fixture_slot(3, 2, SPELL_LINE_FOG);
        pass(&mut w);
        // The plain figure keeps the night range (4): three cells in, five out.
        assert!(w.visible_to(1, Cell::new(13, 10)));
        assert!(!w.visible_to(1, Cell::new(15, 10)));
        // Illuminate blends at full day: 20 cells instead of 4.
        assert!(
            w.visible_to(1, Cell::new(61, 10)),
            "Illuminate sees further"
        );
        // Fog caps at three cells (`dx*dx < 3*3`): two in, three out, though the race sees 4.
        assert!(w.visible_to(1, Cell::new(12, 50)));
        assert!(!w.visible_to(1, Cell::new(13, 50)));
    }

    #[test]
    fn left_ground_stays_lit_then_fades_on_the_tick() {
        let mut w = world();
        let side = w.grid.size();
        w.visibility.enable(&[1], side);
        put(&mut w, 1, 1, 10, 10);
        pass(&mut w);
        w.figure_mut(1).unwrap().cell = Cell::new(50, 50);
        let light = |w: &World| w.visibility.seat(1).unwrap().light(11, 10);
        // 150 periods of 60 ticks keep the level.
        for _ in 0..(150 * 60 / FOG_PERIOD) - 2 {
            pass(&mut w);
        }
        assert_eq!(light(&w), fog::LIGHT_SEEN);
        for _ in 0..(20 * 60 / FOG_PERIOD) {
            pass(&mut w);
        }
        assert_eq!(light(&w), fog::LIGHT_EXPLORED);
    }
}
