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
//! `Explored`, then runs its observers over the sight test of `fog.rs`:
//!
//! * the live figures of the seat's clan ([`World::clan_of`], the player clan byte `0x00678D30`)
//!   with their race's day/night sight blended by the daylight, eye +175; other own-clan figures
//!   with the avatar job task get 20 cells at eye +175; the seat's own live avatar gets **80
//!   cells** at eye +175 on top of its race sight (`0x0089A40B` step `0x21`, FOG-01-AVATAR);
//! * a dead figure that still carries loot, whatever its owner or clan: 3 cells, eye +175
//!   (FOG-01-LOOT-CORPSE);
//! * the seat's buildings and claimed monuments with power: 20 cells, eye +300.
//!
//! Scripted reveals ([`Visibility::reveal`]) mark cells explored. [`seat_observers`] is the one
//! builder of that observer list (the AI's [`SeatSight`] uses it too for seats the world does not
//! track).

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

/// The sight of the local player's own avatar (`0x0089A40B` step `0x21`, `0x0089A4EF..0x0089A632`):
/// `0x0089A8CD(position, 0x50, 0xAF)` - **80 cells** at eye +175, a constant, not the race's
/// day/night sight and not touched by the spell lines (FOG-01-AVATAR). It comes on top of the
/// avatar's own entry in the per-cycle figure list (`0x0089806A` pushes the local avatar into the
/// `+0x3C` list like every other own-clan figure).
pub const AVATAR_RANGE: u16 = 80;
/// Another figure of the local clan with the avatar job task (`0x00679DA0`, task 10) is put in the
/// `+0x48` list by `0x008981BD..0x00898224` and run by step `0x21` with
/// `0x0089A8CD(position, 0x14, 0xAF)`: **20 cells** at eye +175, whatever its race's sight.
pub const CLAN_AVATAR_RANGE: u16 = 20;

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
/// The observers one seat's fog pass runs (FOG-01, FOG-01-AVATAR, FOG-01-CLAN-AVATAR,
/// FOG-01-LOOT-CORPSE). The original builds two lists at the start of its fog cycle (`0x0089806A`,
/// step 0):
///
/// * the **figure list** (`+0x3C`, run over steps 1..0x1A by `0x008986D4`): every live figure of
///   the local player's clan (clan byte `0x00678D30` == the local player's), the local player's own
///   avatar included; each looks with its race's sight (`0x006FE2F4`, day/night blend, siege
///   units and the Illuminate line at full day, the Fog line capped at 3) or, when it is not live
///   and still carries loot (flag `0x200`), with **3 cells whatever its owner or clan**
///   (`0x008981EB..0x00898224` -> `0x0089A8CD(pos, 3, 0xAF)`);
/// * the **avatar-kind list** (`+0x48`, run by step `0x21` before the local avatar): live figures
///   of the local clan whose current job task is the avatar kind (`0x00679DA0`, task 10) and that
///   are not the local player's own avatar - 20 cells at eye +175.
///
/// Step `0x21` then gives the local player's live avatar its own observer: **80 cells** at eye
/// +175 (`0x0089A8CD(pos, 0x50, 0xAF)`), a constant that follows neither the day/night blend nor
/// the spell lines. Finished, standing buildings of the seat's clan see 20 cells at eye +300
/// (`0x0089850B`: `0x00679C60` life != 0 and `0x00679CA0` complete; the list `0x006A2040` is
/// built per player slot of the local clan, so an ally's buildings count) and claimed monuments
/// with power of the same clan see like them (`0x006A27A0`, `0x0089889C`); the scripted reveals
/// are not observers here.
///
/// The "local player" of a seat's fog is the seat itself: visibility is world state keyed by
/// seat, so each tracked seat's own avatar is the one that sees 80 cells and each seat's clan is
/// `World::clan_of(seat)`. The local avatar is `experience::avatar_of(world, seat)` (the figure of
/// job task 10, else the avatar-shaped figure of the seat).
pub fn seat_observers(world: &World, seat: u16) -> Vec<Observer> {
    let light = world.daylight();
    let local_clan = world.clan_of(seat);
    let local_avatar = crate::experience::avatar_of(world, seat);
    let mut observers = Vec::new();
    for (index, f) in world.figures() {
        if f.is_free() {
            continue;
        }
        // Live = the owner slot is used and the figure is neither dead nor reserved-only
        // (0x005BE4D0: owner word != 0xFFFF and flags & 0x0A == 0; the record offset 0x1C of
        // the in-memory record is the owner word, 0x16 the flags).
        let live = !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY);
        if !live {
            // A dead figure that still carries loot is in the figure list whatever its owner or
            // clan: three cells, eye +175 (0x008981EB, 0x008986D4: the slot test fails, the
            // 0x200 flag passes -> 0x0089A8CD(pos, 3, 0xAF)).
            if f.has_flag(figure_flags::HAS_LOOT) {
                observers.push(Observer {
                    cell: f.cell,
                    range: fog::CORPSE_RANGE,
                    eye: fog::EYE_FIGURE,
                });
            }
            continue;
        }
        if world.clan_of(f.owner) != local_clan {
            continue;
        }
        // A live own-clan figure with the avatar job task that is not the local avatar: the
        // +0x48 list, 20 cells at eye +175, not its race's sight (0x0089A4EF..0x0089A582).
        if f.job.task == crate::figure::KIND_AVATAR && Some(index) != local_avatar {
            observers.push(Observer {
                cell: f.cell,
                range: CLAN_AVATAR_RANGE,
                eye: fog::EYE_FIGURE,
            });
            continue;
        }
        // The engine blends the sight at the full-day light for a siege unit (0x006B34D0)
        // or a figure whose active spell is the line **Illuminate** (line 11 of
        // sql_spellline.lua; 0x006FE4EA(fig, 0xB) -> 0x0072A980 = `CGdSpell::GetSpellLine`).
        let light = sight_light(
            SIEGE_UNITS.contains(&f.unit_id),
            world.has_spell_line(index, SPELL_LINE_ILLUMINATE),
            light,
        );
        let mut range = match world.battle.as_ref() {
            Some(rules) if rules.race(f.race).is_some() => {
                u16::from(rules.vis_range(f.race, light))
            }
            _ => DEFAULT_SIGHT,
        };
        // The spell line **Fog** (10) caps the sight at three cells
        // (0x006FE4EA(fig, 10) -> 0x00704F50 = min).
        if world.has_spell_line(index, SPELL_LINE_FOG) {
            range = range.min(fog::CORPSE_RANGE);
        }
        observers.push(Observer {
            cell: f.cell,
            range,
            eye: fog::EYE_FIGURE,
        });
    }
    // Step 0x21: the local player's own avatar, when live, sees 80 cells at eye +175
    // (0x0089A5B2..0x0089A632) - a constant range, on top of its race-sight entry above.
    if let Some(index) = local_avatar {
        if let Some(f) = world.figure(index) {
            if !f.is_free() && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY) {
                observers.push(Observer {
                    cell: f.cell,
                    range: AVATAR_RANGE,
                    eye: fog::EYE_FIGURE,
                });
            }
        }
    }
    if seat != 0 {
        // The building list (0x0089806A loop 1, 0x006A2040): 0x006A2040 collects the buildings
        // of every player slot whose clan byte (0x00678D30) equals the local player's, so an
        // ally's buildings light the seat's fog too. The building pass 0x0089850B tests every
        // entry twice before it looks (range 20, eye +300):
        // * 0x00679C60: the life word (+0x11) is not 0 - a fallen building in its sink window
        //   (RTS-01-105, RTS-01-04: the word our BuildingRecord::health holds) is no observer;
        // * 0x00679CA0: bit 0 of the flags byte (+0x0C) is set - only a finished building sees
        //   (BuildingRecord::is_complete, building_flags::COMPLETE); an unfinished site sees
        //   nothing.
        for r in world.rts.records.values() {
            if world.clan_of(r.owner) != local_clan || r.health == 0 || !r.is_complete() {
                continue;
            }
            observers.push(Observer {
                cell: r.cell,
                range: fog::BUILDING_RANGE,
                eye: fog::EYE_BUILDING,
            });
        }
        // A claimed monument sees like an own building: the observer pass has a second list
        // after the buildings (0x0089806A loop 2, 0x006A27A0 per player slot of the same clan) -
        // the special slots whose power word (`+0xC`) is not 0 - and it gives each range 20 and
        // eye +300 (0x0089889C; the building list is 0x0089850B). An ally's claimed monument
        // counts; a stone battered to 0 power sees nothing (O5-19, RTS-01-04).
        for m in world.rts.monuments.values() {
            if world.clan_of(m.owner) == local_clan && m.power != 0 {
                observers.push(Observer {
                    cell: m.cell,
                    range: fog::BUILDING_RANGE,
                    eye: fog::EYE_BUILDING,
                });
            }
        }
    }
    observers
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
            let observers = seat_observers(self, seat);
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

    /// A flat map large enough for an 80-cell sight all round (the 64-cell map clips it): used
    /// by the FOG-01-AVATAR tests.
    fn big_world() -> World {
        World::new(MapGrid::flat(256), JobTable::from_millis(&[]))
    }

    /// An ordinary soldier of the seat (not its avatar: a unit row and race 1 keep it out of the
    /// avatar shape), used where the test wants a plain figure observer.
    fn put(w: &mut World, index: u16, owner: u16, x: u16, y: u16) {
        w.insert(
            index,
            Figure {
                owner,
                cell: Cell::new(x, y),
                race: 1,
                unit_id: 1,
                ..Figure::default()
            },
        );
    }

    /// The seat's avatar: race 0, no unit row, current job task the avatar kind (`KIND_AVATAR`,
    /// 10, as `experience::avatar_of` looks for it).
    fn put_avatar(w: &mut World, index: u16, owner: u16, x: u16, y: u16) {
        let mut f = Figure {
            owner,
            cell: Cell::new(x, y),
            ..Figure::default()
        };
        f.job.task = crate::figure::KIND_AVATAR;
        w.insert(index, f);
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

    /// FOG-01-AVATAR (`0x0089A40B` step `0x21`, `0x0089A5B2..0x0089A632`): the local player's own
    /// avatar sees 80 cells at eye +175 on top of its race's sight, by day and by night alike: the
    /// range is the constant 0x50 of `0x0089A8CD(pos, 0x50, 0xAF)`, not the race's day/night
    /// blend. The spell line Fog caps only the race-sight entry (`+0x3C` list) and leaves the 80
    /// standing.
    #[test]
    fn the_local_avatar_sees_eighty_cells_by_day_and_night() {
        use crate::battle::RaceBattle;
        // Race 0 (the hero): day 20, night 10, as the install's chunk 2022 holds it.
        let row = RaceBattle {
            vis_day: 20,
            vis_night: 10,
            ..RaceBattle::default()
        };
        // Day: tick 0 is 07:00, full day, and a fog period boundary.
        let mut day = big_world();
        let side = day.grid.size();
        day.visibility.enable(&[1], side);
        day.set_battle_rules(crate::battle::BattleRules::from_rows(&[(0, row)], &[]));
        put_avatar(&mut day, 1, 1, 10, 10);
        pass(&mut day);
        assert!(
            day.visible_to(1, Cell::new(30, 10)),
            "well beyond the race's 20"
        );
        assert!(day.visible_to(1, Cell::new(10 + 79, 10)), "79 cells east");
        assert!(
            !day.visible_to(1, Cell::new(10 + 80, 10)),
            "80 cells is outside"
        );
        assert_eq!(day.figure(1).unwrap().race, 0);

        // Night: the same flat world, the clock at daylight 0 (the race's night sight is 10).
        let mut night = big_world();
        night.visibility.enable(&[1], side);
        night.set_battle_rules(crate::battle::BattleRules::from_rows(&[(0, row)], &[]));
        let mut tick = 0u64;
        while crate::daytime::daylight(tick, None) != 0 {
            tick += FOG_PERIOD;
        }
        night.tick = tick;
        put_avatar(&mut night, 1, 1, 10, 10);
        pass(&mut night);
        assert!(
            night.visible_to(1, Cell::new(10 + 79, 10)),
            "the 80 cells do not follow the time of day"
        );
        assert!(!night.visible_to(1, Cell::new(10 + 80, 10)));

        // The Fog line (10) caps the race-sight entry, not the constant 80 of step 0x21.
        let mut fogged = big_world();
        fogged.visibility.enable(&[1], side);
        fogged.set_battle_rules(crate::battle::BattleRules::from_rows(&[(0, row)], &[]));
        put_avatar(&mut fogged, 1, 1, 10, 10);
        fogged
            .handlers
            .spell_table
            .fixture_slot(1, 1, SPELL_LINE_FOG);
        pass(&mut fogged);
        assert!(fogged.visible_to(1, Cell::new(10 + 79, 10)));
    }

    /// FOG-01-AVATAR, the `+0x48` list (`0x008981BD..0x00898224`, step `0x21`
    /// `0x0089A4EF..0x0089A582`): another live figure of the local clan with the avatar job task
    /// (and not the local avatar) sees 20 cells at eye +175, not its race's sight; a figure of
    /// another clan with the avatar job task is no observer at all.
    #[test]
    fn another_avatar_of_the_clan_sees_twenty_cells() {
        use crate::battle::RaceBattle;
        let row = RaceBattle {
            vis_day: 40,
            vis_night: 40,
            ..RaceBattle::default()
        };
        let mut w = big_world();
        let side = w.grid.size();
        w.visibility.enable(&[1, 2], side);
        w.set_battle_rules(crate::battle::BattleRules::from_rows(&[(0, row)], &[]));
        put_avatar(&mut w, 1, 1, 10, 10);
        put_avatar(&mut w, 2, 2, 100, 100);
        // Not allied: seat 2 is its own clan, so its avatar is not an observer for seat 1.
        pass(&mut w);
        assert!(!w.visible_to(1, Cell::new(100 + 19, 100)));
        assert!(!w.visible_to(1, Cell::new(100 + 5, 100)));
        // Allied (the lobby's team byte, `0x00678D30`): the same figure is in the +0x48 list and
        // sees 20 cells - not its race's 40.
        w.set_clan(1, 5);
        w.set_clan(2, 5);
        w.visibility.set_seat(1, FogOfWar::new(side));
        pass(&mut w);
        assert!(w.visible_to(1, Cell::new(100 + 19, 100)), "19 cells: in");
        assert!(
            !w.visible_to(1, Cell::new(100 + 20, 100)),
            "20 cells: out, the +0x48 list is fixed at 20, not the race's 40"
        );
    }

    /// FOG-01-LOOT-CORPSE (`0x008981EB..0x00898224`): a dead figure that still carries loot is an
    /// observer for the seat with 3 cells whatever its owner or clan; a foreign live figure is
    /// not an observer, nor a foreign corpse without loot.
    #[test]
    fn a_foreign_lootable_corpse_sees_three_cells() {
        let mut w = big_world();
        let side = w.grid.size();
        w.visibility.enable(&[1], side);
        put_avatar(&mut w, 1, 1, 10, 10);
        // A foreign corpse with loot far away, a foreign live figure, a foreign bare corpse.
        put(&mut w, 2, 2, 200, 200);
        w.figure_mut(2).unwrap().flags |= figure_flags::DEAD | figure_flags::HAS_LOOT;
        put(&mut w, 3, 3, 220, 200);
        put(&mut w, 4, 4, 240, 200);
        w.figure_mut(4).unwrap().flags |= figure_flags::DEAD;
        pass(&mut w);
        assert!(w.visible_to(1, Cell::new(202, 200)), "loot: 3 cells");
        assert!(!w.visible_to(1, Cell::new(204, 200)), "and no further");
        assert!(
            !w.visible_to(1, Cell::new(220, 200)),
            "a foreign live figure sees nothing for us"
        );
        assert!(!w.visible_to(1, Cell::new(221, 200)));
        assert!(
            !w.visible_to(1, Cell::new(242, 200)),
            "a bare corpse sees nothing"
        );
        // The corpse's own seat still sees around its live figure only.
        assert!(w.visible_to(3, Cell::new(220, 200)));
    }

    /// FOG-01-BUILDINGS (`0x0089850B`, `0x0089806A` loop 1 `0x006A2040`): the building pass tests
    /// every entry twice before it looks (range 20, eye +300): `0x00679C60` (the life word +0x11,
    /// `BuildingRecord::health`, is not 0 - a fallen building in its sink window sees nothing) and
    /// `0x00679CA0` (bit 0 of the flags byte, `building_flags::COMPLETE`, `is_complete`). An
    /// unfinished site sees nothing; a finished building sees 20 cells; another seat's building
    /// sees nothing for this seat.
    #[test]
    fn an_unfinished_site_sees_nothing_and_a_finished_building_twenty_cells() {
        use crate::rts::construction::{building_flags, BuildingRecord};
        let record = |owner: u16, cell: Cell, flags: u8, health: u16| BuildingRecord {
            cell,
            owner,
            kind: 1,
            flags,
            health,
            life_current_max: 100,
            life_max: 100,
            ..BuildingRecord::default()
        };
        let mut w = big_world();
        let side = w.grid.size();
        w.visibility.enable(&[1, 2], side);
        let site = Cell::new(50, 50);
        w.rts
            .records
            .insert(1, record(1, site, building_flags::STANDING, 1));
        w.buildings.insert(
            1,
            crate::buildings::Building {
                cell: site,
                owner: 1,
                kind: 1,
            },
        );
        pass(&mut w);
        assert!(
            !w.visible_to(1, Cell::new(60, 50)),
            "an unfinished site sees nothing"
        );
        assert!(!w.visible_to(1, site));

        // Finished (0x00679CA0): 20 cells at eye +300.
        w.rts.records.get_mut(&1).unwrap().flags |= building_flags::COMPLETE;
        pass(&mut w);
        assert!(w.visible_to(1, Cell::new(60, 50)), "10 cells: in");
        assert!(w.visible_to(1, Cell::new(69, 50)), "19 cells: in");
        assert!(!w.visible_to(1, Cell::new(70, 50)), "20 cells: out");

        // Fallen (0x00679C60: life 0, the sink window): nothing, though still in the tables.
        w.rts.records.get_mut(&1).unwrap().health = 0;
        w.visibility.set_seat(1, FogOfWar::new(side));
        pass(&mut w);
        assert!(
            !w.visible_to(1, Cell::new(60, 50)),
            "a fallen building sees nothing"
        );
        assert!(
            w.buildings.get(1).is_some(),
            "the fallen record is still there"
        );

        // Restored, and unlike a building of another seat (its own clan).
        w.rts.records.get_mut(&1).unwrap().health = 100;
        w.rts.records.insert(
            2,
            record(
                2,
                Cell::new(100, 100),
                building_flags::STANDING | building_flags::COMPLETE,
                100,
            ),
        );
        w.visibility.set_seat(1, FogOfWar::new(side));
        w.visibility.set_seat(2, FogOfWar::new(side));
        pass(&mut w);
        assert!(
            !w.visible_to(1, Cell::new(110, 100)),
            "another seat's building"
        );
        assert!(w.visible_to(2, Cell::new(110, 100)), "its own seat sees it");
        assert!(
            w.visible_to(1, Cell::new(60, 50)),
            "standing again: 10 cells in"
        );
    }

    /// FOG-01-ALLIES: the building list (`0x006A2040`) and the monument list (`0x006A27A0`) are
    /// collected per player slot of the local clan (`0x00678D30`): an ally's finished, standing
    /// building and an ally's claimed monument with power see 20 cells for the seat; an enemy's
    /// do not.
    #[test]
    fn an_allies_building_and_monument_give_sight_an_enemys_do_not() {
        use crate::rts::construction::{building_flags, BuildingRecord};
        let record = |owner: u16, cell: Cell| BuildingRecord {
            cell,
            owner,
            kind: 1,
            flags: building_flags::STANDING | building_flags::COMPLETE,
            health: 100,
            life_current_max: 100,
            life_max: 100,
            ..BuildingRecord::default()
        };
        let monument = |owner: u16, cell: Cell, power: u16| crate::rts::monument::Monument {
            object: 1,
            kind: 0,
            cell,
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
        let mut w = big_world();
        let side = w.grid.size();
        w.visibility.enable(&[1, 2, 3], side);
        // Seat 1 and seat 2 are allies (one clan byte); seat 3 is an enemy.
        w.set_clan(1, 5);
        w.set_clan(2, 5);
        w.set_clan(3, 9);
        // Ally's and enemy's finished, standing buildings.
        w.rts.records.insert(1, record(2, Cell::new(40, 40)));
        w.rts.records.insert(2, record(3, Cell::new(80, 40)));
        // Ally's and enemy's claimed monuments with power.
        w.rts
            .monuments
            .insert(1, monument(2, Cell::new(40, 120), 100));
        w.rts
            .monuments
            .insert(2, monument(3, Cell::new(80, 120), 100));
        pass(&mut w);
        assert!(
            w.visible_to(1, Cell::new(55, 40)),
            "ally's building: 15 cells in"
        );
        assert!(
            w.visible_to(1, Cell::new(59, 40)),
            "ally's building: 19 cells in"
        );
        assert!(
            !w.visible_to(1, Cell::new(60, 40)),
            "ally's building: 20 cells out"
        );
        assert!(
            !w.visible_to(1, Cell::new(85, 40)),
            "enemy's building: nothing"
        );
        assert!(
            w.visible_to(1, Cell::new(55, 120)),
            "ally's monument: 15 cells in"
        );
        assert!(
            !w.visible_to(1, Cell::new(60, 120)),
            "ally's monument: 20 cells out"
        );
        assert!(
            !w.visible_to(1, Cell::new(85, 120)),
            "enemy's monument: nothing"
        );
        // Seat 3's own view has its own building, not the ally clan's.
        assert!(w.visible_to(3, Cell::new(85, 40)));
        assert!(!w.visible_to(3, Cell::new(55, 40)));
    }

    /// FOG-01-AVATAR, the cost counted: on flat ground the 80-cell observer sees 19,997 cells
    /// (own cell included) out of the 25,920 candidate visits `0x0089A8CD` walks. 20,069 lattice
    /// cells lie inside `dx^2 + dy^2 < 80^2`; 72 of them fail the horizon test because the slopes
    /// truncate toward zero (`(0 - 175 + 100) / dist` is 0 beyond 75 cells while the horizon holds
    /// -2 or lower), the engine's own arithmetic (`0x00898975`). No spread or cache is used:
    /// one pass, the same result every time.
    #[test]
    fn the_avatar_sight_counts_its_cells_on_flat_ground() {
        let mut w = World::new(MapGrid::flat(256), JobTable::from_millis(&[]));
        let side = w.grid.size();
        w.visibility.enable(&[1], side);
        put_avatar(&mut w, 1, 1, 100, 100);
        pass(&mut w);
        let visible = (0..side)
            .flat_map(|y| (0..side).map(move |x| Cell::new(x, y)))
            .filter(|c| w.visible_to(1, *c))
            .count();
        assert_eq!(visible, 19_997);
        assert!(w.visible_to(1, Cell::new(100 + 79, 100)));
        assert!(!w.visible_to(1, Cell::new(100 + 80, 100)));
        // Deterministic: a second world with the same state reaches the same set.
        let mut again = World::new(MapGrid::flat(256), JobTable::from_millis(&[]));
        again.visibility.enable(&[1], side);
        put_avatar(&mut again, 1, 1, 100, 100);
        pass(&mut again);
        assert_eq!(
            again.visibility.seat(1).unwrap().state_bytes(),
            w.visibility.seat(1).unwrap().state_bytes()
        );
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
