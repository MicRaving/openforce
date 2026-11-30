// SPDX-License-Identifier: GPL-3.0-or-later
//! Fog of war (FOG-01): which cells the player has seen, and which it sees now.
//!
//! The original keeps a `CDrwUnexplored` object per view: four byte planes of 1024 x 1024 cells
//! (`0x0089928D` reads them from save chunk `0xFA2`), a fading copy of them that becomes the
//! texture of the 3-D view (`0x0089A79C`), and a line-of-sight routine that an observer runs over
//! the cells around it (`0x0089A8CD` rings and rows, `0x00898975` per cell). This module holds
//! the rule of that routine and a three-state summary of the planes:
//!
//! * `Unexplored`: plane value 0 (black in the 3-D view and on the minimap);
//! * `Explored`: seen once, not seen now (the engine fades a seen cell down to brightness 0x3F,
//!   and units on it are hidden: `0x0089913F` tests `>= 0x40`);
//! * `Visible`: inside an observer's sight now (plane value 0xFF).
//!
//! # Exact (read from the executable)
//!
//! * The sight test of one cell (`0x00898975`): the cell must lie inside the grid and satisfy
//!   `dx^2 + dy^2 < max(2, range^2)`; its slope is `(height - eye) / dist` with `dist` the engine's
//!   octagonal distance (long axis + 13/32 short axis, `0x00699EB0`) and `eye` the observer's cell
//!   height plus a bonus (175 for a figure, 300 for a building, 675 for a scripted reveal); a
//!   horizon of 256 angle buckets, initialised to -100000, remembers the highest slope seen in
//!   each direction; the cell is visible when `(slope_num + 100) / dist` exceeds the horizon at the
//!   cell centre's bucket, and then raises the horizon over the buckets its corners span.
//! * The angle bucket (`0x0075069C`, 32 steps per octant, slope based, not a true arc) and the
//!   corner pair (`0x0075074A`, corners at plus or minus half a cell).
//! * The visiting order (`0x0089A8CD`): the observer's row outwards (right, left), then rows
//!   `+1, -1, +2, -2, ...`, each starting with the observer's column and then going outwards
//!   (right, left). The order matters because the horizon only knows what was visited before.
//! * Buildings see 20 cells (eye +300); a figure sees its race's `DayVisRange` / `NightVisRange`
//!   cells (chunk 2022, `0x0066D940`), a dead figure with loot sees 3 (`0x008986D4`).
//!
//! # Draft
//!
//! * The day/night weight of the sight range (`0x006ACC30`) uses constants that live in memory
//!   the file does not hold; [`day_weight`] uses 05:00 to 07:00 and 17:00 to 19:00 for the dusk
//!   and dawn ramps.
//! * The engine fades a seen cell over 150 passes and time-slices the passes over the map; here a
//!   pass sets `Visible` at once and the next pass demotes what nobody sees to `Explored`.
//! * The observer's own cell and its eight neighbours are always visible (the engine never
//!   visits the own cell; the soft ring of `0x00897B48` covers the rest).
//!
//! # The lit level (exact rule, without the engine's slow decay)
//!
//! [`FogOfWar::light_plane`] gives the level the engine's view tests read: seen `0xFF`, a soft
//! rim of `0xC0`, `0x80`, `0x40` grown by four-neighbour steps from the seen cells
//! (`0x00897B48`), explored `0x3F`, unexplored 0. Figures and buildings show from `0x40` up
//! (`0x0089913F`), map objects wherever the level is above 0 (`0x00891E10`).
//!
//! The state is deterministic: observers are visited in the order the caller gives them.

use crate::figure::Cell;
use crate::map::MapGrid;

/// What the player knows of a cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FogState {
    Unexplored,
    Explored,
    Visible,
}

/// Eye height added to a figure's ground height (`0x008986D4`).
pub const EYE_FIGURE: u16 = 175;
/// Eye height added to a building's ground height (`0x0089850B`).
pub const EYE_BUILDING: u16 = 300;
/// Eye height of a scripted reveal (`0x0089863F`).
pub const EYE_REVEAL: u16 = 675;
/// A building's sight, in cells.
pub const BUILDING_RANGE: u16 = 20;
/// The sight of a dead figure that still carries loot.
pub const CORPSE_RANGE: u16 = 3;

/// The lit level of a cell an observer sees now (plane 0 `0xFF`).
pub const LIGHT_SEEN: u8 = 0xFF;
/// The level a seen cell decays to once nobody sees it (`0x00897B48`'s floor).
pub const LIGHT_EXPLORED: u8 = 0x3F;
/// From this level up a cell shows figures and buildings and counts as visible (`0x0089913F`).
pub const LIGHT_SHOWS_UNITS: u8 = 0x40;
/// How many cells the soft rim reaches beyond the seen ones (`0x00897B48`: `0xC0`, `0x80`,
/// `0x40`).
pub const RIM_CELLS: u8 = 3;

/// Periods a cell keeps its level after it was last seen or rimmed: plane 3's start value
/// `+0x18`, `0x96` in a single-player game (`0x0089A3B1`; `0x1E` while `SetLANMode` is on).
pub const DECAY_TIMER: u8 = 0x96;
/// The same timer in a LAN game: `CDrwUnexplored::SetLANMode` (`0x0089A3B1`, tolua
/// `CDrwGameView:SetLANMode` `0x007C2DC0`) shortens `+0x18` from `0x96` to `0x1E`, so a cell
/// nobody sees starts to fade after 30 periods (3 min of game time) instead of 150.
pub const LAN_DECAY_TIMER: u8 = 0x1E;
/// Ticks per decay period: the cycle counts the tick counter's progress in sixties
/// (`0x0089A40B`, step `0x32`), one period per 6 s of game time.
pub const DECAY_PERIOD_TICKS: u32 = 60;
/// Level lost per period once the timer is out (`0x00897B48`).
pub const DECAY_STEP: u8 = 16;
/// The marker of the planes trailer of an encoded fog section.
const PLANES_TAG: u8 = b'L';

/// Append a byte plane as runs `{u8 value, u16 count}`.
fn push_plane(out: &mut Vec<u8>, plane: &[u8]) {
    let mut value: Option<u8> = None;
    let mut run = 0u32;
    for v in plane {
        if value == Some(*v) {
            run += 1;
            continue;
        }
        if let Some(previous) = value {
            push_run(out, previous, run);
        }
        value = Some(*v);
        run = 1;
    }
    if let Some(last) = value {
        push_run(out, last, run);
    }
}

/// Read a byte plane of `want` cells written by [`push_plane`].
fn read_plane(bytes: &[u8], at: &mut usize, want: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(want.min(1 << 20));
    while out.len() < want {
        let value = *bytes.get(*at)?;
        let count = usize::from(u16::from_le_bytes([
            *bytes.get(*at + 1)?,
            *bytes.get(*at + 2)?,
        ]));
        *at = at.checked_add(3)?;
        if count == 0 || out.len().checked_add(count)? > want {
            return None;
        }
        out.resize(out.len() + count, value);
    }
    Some(out)
}

/// The rim's level `step` cells beyond the seen area: `0xC0`, `0x80`, `0x40`.
pub fn rim_level(step: u8) -> u8 {
    let step = u32::from(step.clamp(1, RIM_CELLS));
    (0x100 - 0x40 * step) as u8
}

const HORIZON_FLOOR: i32 = -100_000;
const BUCKETS: usize = 256;
/// The largest map side a decoded fog section accepts (a bound before allocating, not a rule).
const MAX_SIDE: u16 = 4096;

/// Append one run to an encoded fog section, splitting runs above the 16-bit count.
fn push_run(out: &mut Vec<u8>, state: u8, mut run: u32) {
    while run > 0 {
        let n = run.min(u32::from(u16::MAX)) as u16;
        out.push(state);
        out.extend_from_slice(&n.to_le_bytes());
        run -= u32::from(n);
    }
}

/// One observer: where it stands, how far it sees, how high its eye is above the ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Observer {
    pub cell: Cell,
    pub range: u16,
    pub eye: u16,
}

/// The weight (0 = night, 256 = day) between a race's night and day sight: draft ramps, see the
/// module note. `fraction` is the 16-bit day fraction ([`crate::daytime::day_fraction`]).
pub fn day_weight(fraction: u16) -> u16 {
    const DAWN: u32 = 0x1555; // 05:00
    const FULL: u32 = 0x1D55; // 07:00
    let f = u32::from(fraction);
    let f = if f > 0x8000 { 0x1_0000 - f } else { f };
    if f >= FULL {
        256
    } else if f <= DAWN {
        0
    } else {
        ((f - DAWN) * 256 / (FULL - DAWN)) as u16
    }
}

/// A race's sight range: `(day * weight + night * (256 - weight)) / 256` (`0x0066D940`).
pub fn sight_range(day: u8, night: u8, weight: u16) -> u16 {
    let w = u32::from(weight.min(256));
    ((u32::from(day) * w + u32::from(night) * (256 - w)) >> 8) as u16
}

/// The engine's angle bucket of the direction `(x0, y0) -> (x1, y1)` (fixed point, 256 per cell),
/// 0..=255 (`0x0075069C`).
pub fn angle_bucket(x0: i64, y0: i64, x1: i64, y1: i64) -> u16 {
    let r = if x1 < x0 {
        let dx = x0 - x1;
        if y0 <= y1 {
            let dy = y1 - y0;
            if dy <= dx {
                dy * 32 / dx.max(1) + 0xbf
            } else {
                0xff - dx * 32 / dy.max(1)
            }
        } else {
            let dy = y0 - y1;
            if dx < dy {
                dx * 32 / dy.max(1) + 0x7f
            } else {
                0xbf - dy * 32 / dx.max(1)
            }
        }
    } else {
        let dx = x1 - x0;
        if y1 < y0 {
            let dy = y0 - y1;
            if dy <= dx {
                dy * 32 / dx.max(1) + 0x3f
            } else {
                0x7f - dx * 32 / dy.max(1)
            }
        } else {
            let dy = y1 - y0;
            if dx < dy {
                dx * 32 / dy.max(1)
            } else {
                0x3f - dy * 32 / dx.max(1)
            }
        }
    };
    (r & 0xffff) as u16 & 0xff
}

/// The two corner buckets of the target cell `(tx, ty)` seen from `(ox, oy)` (`0x0075074A`).
fn corner_buckets(ox: i64, oy: i64, tx: i64, ty: i64) -> (u16, u16) {
    let (o_x, o_y) = (ox * 256, oy * 256);
    let (cx, cy) = (tx * 256, ty * 256);
    let a = |x: i64, y: i64| angle_bucket(o_x, o_y, x, y);
    if tx < ox {
        if ty < oy {
            (a(cx + 0x80, cy - 0x80), a(cx - 0x80, cy + 0x80))
        } else {
            (a(cx - 0x80, cy - 0x80), a(cx + 0x80, cy + 0x80))
        }
    } else if ty < oy {
        (a(cx + 0x80, cy + 0x80), a(cx - 0x80, cy - 0x80))
    } else {
        (a(cx - 0x80, cy + 0x80), a(cx + 0x80, cy - 0x80))
    }
}

/// Raise `horizon[from..=to]` (wrapping at 256) to at least `value` (`0x00897AC2`).
fn raise(horizon: &mut [i32; BUCKETS], from: u16, to: u16, value: i32) {
    let mut i = usize::from(from) % BUCKETS;
    let end = usize::from(to) % BUCKETS;
    let mut guard = 0;
    loop {
        if let Some(h) = horizon.get_mut(i) {
            if *h < value {
                *h = value;
            }
        }
        if i == end || guard > BUCKETS {
            break;
        }
        i = (i + 1) % BUCKETS;
        guard += 1;
    }
}

/// The fog of one player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FogOfWar {
    side: u16,
    cells: Vec<FogState>,
    /// The lit level per cell (the engine's lit plane, see [`FogOfWar::light_plane`]).
    lit: Vec<u8>,
    /// The decay timer per cell (plane 3): periods of [`DECAY_PERIOD_TICKS`] before a cell
    /// nobody sees starts to fade.
    timer: Vec<u8>,
    /// Ticks handed to [`FogOfWar::decay`] that have not yet made a whole period.
    pending: u32,
    /// The LAN decay mode (`0x0089A3B1`): a timer start of [`LAN_DECAY_TIMER`] instead of
    /// [`DECAY_TIMER`]. Sim state - it decides when cells fade, so every peer must agree on it
    /// (hashed with the planes; set once at a LAN world's build, NET-03).
    lan: bool,
}

impl FogOfWar {
    /// One seat's fog for the world hash (MP-01): all four planes, the pending counter and the
    /// LAN decay mode.
    pub(crate) fn sync_hash(&self, h: &mut crate::sync::SyncHasher) {
        let FogOfWar {
            side,
            cells,
            lit,
            timer,
            pending,
            lan,
        } = self;
        h.u16(*side);
        h.u32(*pending);
        h.bool(*lan);
        h.len(cells.len());
        for c in cells.chunks(8) {
            let mut w = 0u64;
            for (i, s) in c.iter().enumerate() {
                w |= u64::from(*s as u8) << (8 * i);
            }
            h.u64(w);
        }
        h.bytes(lit);
        h.bytes(timer);
    }

    /// Everything unexplored.
    pub fn new(side: u16) -> Self {
        let n = usize::from(side) * usize::from(side);
        Self {
            side,
            cells: vec![FogState::Unexplored; n],
            lit: vec![0; n],
            timer: vec![0; n],
            pending: 0,
            lan: false,
        }
    }

    /// Switch the LAN decay mode (`0x0089A3B1`): every timer restarted from now on starts at
    /// [`LAN_DECAY_TIMER`]. A cell's running timer is kept, as the engine's SetLANMode only
    /// writes the start value `+0x18` and not the plane.
    pub fn set_lan_mode(&mut self, on: bool) {
        self.lan = on;
    }

    /// Whether the LAN decay mode is on.
    pub fn lan_mode(&self) -> bool {
        self.lan
    }

    /// The timer a seen or rimmed cell starts at (`+0x18`: `0x96`, or `0x1E` with LAN mode).
    fn timer_start(&self) -> u8 {
        if self.lan {
            LAN_DECAY_TIMER
        } else {
            DECAY_TIMER
        }
    }

    /// The map's side in cells.
    pub fn side(&self) -> u16 {
        self.side
    }

    fn index(&self, x: u16, y: u16) -> Option<usize> {
        (x < self.side && y < self.side)
            .then(|| usize::from(y) * usize::from(self.side) + usize::from(x))
    }

    /// The state of a cell (`Unexplored` outside the map).
    pub fn state(&self, x: u16, y: u16) -> FogState {
        self.index(x, y)
            .and_then(|i| self.cells.get(i).copied())
            .unwrap_or(FogState::Unexplored)
    }

    pub fn is_explored(&self, x: u16, y: u16) -> bool {
        self.state(x, y) != FogState::Unexplored
    }

    pub fn is_visible(&self, x: u16, y: u16) -> bool {
        self.state(x, y) == FogState::Visible
    }

    /// The grid as one byte per cell (0 unexplored, 1 explored, 2 visible), row by row: what the
    /// renderer's veil reads.
    pub fn state_bytes(&self) -> Vec<u8> {
        self.cells.iter().map(|s| *s as u8).collect()
    }

    /// How many cells are explored or visible.
    pub fn explored_count(&self) -> usize {
        self.cells
            .iter()
            .filter(|s| **s != FogState::Unexplored)
            .count()
    }

    /// Everything explored (a map that starts uncovered).
    pub fn reveal_all(&mut self) {
        self.cells.fill(FogState::Explored);
        for l in &mut self.lit {
            *l = (*l).max(LIGHT_EXPLORED);
        }
    }

    /// The fog as a platform dump section: `u16 side`, then run-length encoded cells as
    /// `{u8 state, u16 count}` (0 unexplored, 1 explored, 2 visible; a run above 65,535 cells is
    /// split). The round trip is exact; see [`FogOfWar::decode`].
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(2 + self.cells.len() / 4);
        out.extend_from_slice(&self.side.to_le_bytes());
        let mut state: Option<u8> = None;
        let mut run = 0u32;
        for s in &self.cells {
            let value = *s as u8;
            if state == Some(value) {
                run += 1;
                continue;
            }
            if let Some(previous) = state {
                push_run(&mut out, previous, run);
            }
            state = Some(value);
            run = 1;
        }
        if let Some(last) = state {
            push_run(&mut out, last, run);
        }
        // The lit and timer planes and the pending ticks, so the fade goes on after a load.
        out.push(PLANES_TAG);
        for plane in [&self.lit, &self.timer] {
            push_plane(&mut out, plane);
        }
        let pending = self.pending.min(u32::from(u16::MAX)) as u16;
        out.extend_from_slice(&pending.to_le_bytes());
        // The LAN decay mode (NET-03): a section written before this byte keeps the
        // single-player timer when it is read back.
        out.push(u8::from(self.lan));
        out
    }

    /// The inverse of [`FogOfWar::encode`]; `None` for bytes that do not describe a whole map.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let side = u16::from_le_bytes([*bytes.first()?, *bytes.get(1)?]);
        if side == 0 || side > MAX_SIDE {
            return None;
        }
        let want = usize::from(side) * usize::from(side);
        let mut cells = Vec::with_capacity(want.min(1 << 20));
        let mut at = 2usize;
        while cells.len() < want {
            let state = *bytes.get(at)?;
            let count = usize::from(u16::from_le_bytes([
                *bytes.get(at + 1)?,
                *bytes.get(at + 2)?,
            ]));
            at = at.checked_add(3)?;
            let state = match state {
                0 => FogState::Unexplored,
                1 => FogState::Explored,
                2 => FogState::Visible,
                _ => return None,
            };
            if count == 0 || cells.len().checked_add(count)? > want {
                return None;
            }
            cells.resize(cells.len() + count, state);
        }
        let mut fog = Self {
            side,
            lit: cells
                .iter()
                .map(|s| match s {
                    FogState::Unexplored => 0,
                    FogState::Explored => LIGHT_EXPLORED,
                    FogState::Visible => LIGHT_SEEN,
                })
                .collect(),
            timer: vec![0; want],
            cells,
            pending: 0,
            lan: false,
        };
        if at == bytes.len() {
            // A section written before the planes were kept: the levels follow the states.
            return Some(fog);
        }
        if *bytes.get(at)? != PLANES_TAG {
            return None;
        }
        at += 1;
        fog.lit = read_plane(bytes, &mut at, want)?;
        fog.timer = read_plane(bytes, &mut at, want)?;
        fog.pending = u32::from(u16::from_le_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]));
        at += 2;
        // The LAN decay mode is the section's last byte (NET-03); a section written before it
        // ends here and keeps the single-player timer.
        if let Some(&lan) = bytes.get(at) {
            fog.lan = match lan {
                0 => false,
                1 => true,
                _ => return None,
            };
            at += 1;
        }
        (at == bytes.len()).then_some(fog)
    }

    /// Start a pass: what was visible becomes explored.
    pub fn begin_pass(&mut self) {
        for s in &mut self.cells {
            if *s == FogState::Visible {
                *s = FogState::Explored;
            }
        }
    }

    fn mark(&mut self, x: u16, y: u16, to: FogState) {
        if let Some(i) = self.index(x, y) {
            if let Some(s) = self.cells.get_mut(i) {
                if *s < to {
                    *s = to;
                }
            }
            if let Some(l) = self.lit.get_mut(i) {
                *l = (*l).max(LIGHT_EXPLORED);
            }
        }
    }

    /// One whole pass: demote, run every observer, then lay the soft rim around what is seen.
    /// The rim's cells count as explored from then on: the engine ORs the rim's levels into the
    /// lit planes (`0x00898BDF`), and they decay to the explored level like any seen cell.
    /// Every seen cell and every rim cell is lit (the level ORed in, `0x00898BDF`) and its decay
    /// timer starts again at the fog's timer start (`0x00898975`, `0x00897B48`): `0x96`, or
    /// `0x1E` in a LAN game ([`LAN_DECAY_TIMER`], `0x0089A3B1`).
    pub fn update(&mut self, grid: &MapGrid, observers: &[Observer]) {
        self.begin_pass();
        let timer_start = self.timer_start();
        for o in observers {
            self.observe(grid, *o, FogState::Visible);
        }
        for (i, s) in self.cells.iter().enumerate() {
            if *s == FogState::Visible {
                if let (Some(l), Some(t)) = (self.lit.get_mut(i), self.timer.get_mut(i)) {
                    *l = LIGHT_SEEN;
                    *t = timer_start;
                }
            }
        }
        for (i, step) in self.rim() {
            if let Some(s) = self.cells.get_mut(i) {
                if *s == FogState::Unexplored {
                    *s = FogState::Explored;
                }
            }
            if let (Some(l), Some(t)) = (self.lit.get_mut(i), self.timer.get_mut(i)) {
                *l |= rim_level(step);
                *t = timer_start;
            }
        }
    }

    /// The slow fade of the cells nobody sees (`0x00897B48` in the `0x40` steps of the cycle
    /// `0x0089A40B`, timed by the tick counter). `elapsed` ticks join a remainder; per whole
    /// [`DECAY_PERIOD_TICKS`] every cell's timer counts down by one, and a cell whose timer is
    /// out loses [`DECAY_STEP`] of its level per period down to [`LIGHT_EXPLORED`], but only
    /// while none of its four neighbours is brighter by `0x3F` or more (the fade eats in from
    /// the dark side). A cell where `keeps_lit(x, y)` holds (a map object whose type has
    /// chunk-2050 `Flags` bit `0x80`: the record flag `0x04` that `0x00899000` tests, set at
    /// placement by `0x006C0180` from `0x0066CBB0`) never fades. The two outermost rows and
    /// columns are left alone, as the engine's loop does. Cells are faded in place, row by row.
    /// True when a level or a timer changed.
    pub fn decay(
        &mut self,
        elapsed: u32,
        period: u32,
        keeps_lit: impl Fn(u16, u16) -> bool,
    ) -> bool {
        let period = period.max(1);
        self.pending = self.pending.saturating_add(elapsed);
        let periods = self.pending / period;
        self.pending %= period;
        if periods == 0 {
            return false;
        }
        let units = periods.min(u32::from(u8::MAX)) as u8;
        let drop = (u32::from(DECAY_STEP) * periods).min(255) as u8;
        let side = usize::from(self.side);
        let mut changed = false;
        for y in 2..side.saturating_sub(2) {
            for x in 2..side.saturating_sub(2) {
                if keeps_lit(x as u16, y as u16) {
                    continue;
                }
                let i = y * side + x;
                let Some(t) = self.timer.get_mut(i) else {
                    continue;
                };
                let was = *t;
                *t = t.saturating_sub(units);
                changed |= *t != was;
                if *t != 0 {
                    continue;
                }
                let level = self.lit.get(i).copied().unwrap_or(0);
                if level == 0 {
                    continue;
                }
                let ceiling = u16::from(level) + u16::from(LIGHT_EXPLORED);
                let dim_around = [i + 1, i - 1, i - side, i + side]
                    .into_iter()
                    .all(|n| u16::from(self.lit.get(n).copied().unwrap_or(0)) < ceiling);
                if dim_around {
                    let faded = level.saturating_sub(drop).max(LIGHT_EXPLORED);
                    if let Some(l) = self.lit.get_mut(i) {
                        changed |= *l != faded;
                        *l = faded;
                    }
                }
            }
        }
        changed
    }

    /// The soft rim of `0x00897B48`: every cell that is not seen now but lies within
    /// [`RIM_CELLS`] four-neighbour steps of a seen cell, with its step count (1..=3), in a
    /// fixed order (rings outwards, cells of a ring in the order they were reached).
    pub fn rim(&self) -> Vec<(usize, u8)> {
        let side = usize::from(self.side);
        let mut reached = vec![false; self.cells.len()];
        let mut frontier: Vec<usize> = Vec::new();
        for (i, s) in self.cells.iter().enumerate() {
            if *s == FogState::Visible {
                if let Some(r) = reached.get_mut(i) {
                    *r = true;
                }
                frontier.push(i);
            }
        }
        let mut out = Vec::new();
        for step in 1..=RIM_CELLS {
            let mut next = Vec::new();
            for &i in &frontier {
                let (x, y) = (i % side, i / side);
                let around = [
                    (x + 1 < side).then(|| i + 1),
                    (y > 0).then(|| i - side),
                    (x > 0).then(|| i - 1),
                    (y + 1 < side).then(|| i + side),
                ];
                for n in around.into_iter().flatten() {
                    if let Some(r) = reached.get_mut(n) {
                        if !*r {
                            *r = true;
                            out.push((n, step));
                            next.push(n);
                        }
                    }
                }
            }
            frontier = next;
        }
        out
    }

    /// The original's lit level per cell, row by row (`0x0089913F` and `0x00898EC8` read the
    /// lit planes): seen [`LIGHT_SEEN`], the rim's `0xC0`, `0x80`, `0x40` ORed in by its step;
    /// a cell nobody sees keeps its level for [`DECAY_TIMER`] periods and then fades
    /// ([`FogOfWar::decay`]) to [`LIGHT_EXPLORED`]; unexplored 0. A cell shows figures and
    /// buildings from [`LIGHT_SHOWS_UNITS`] up, and map objects from 1 up (`0x00891E10`).
    pub fn light_plane(&self) -> Vec<u8> {
        self.lit.clone()
    }

    /// Whether two grids show the same: states and levels (the timers aside).
    pub fn same_view(&self, other: &FogOfWar) -> bool {
        self.side == other.side && self.cells == other.cells && self.lit == other.lit
    }

    /// The lit level of one cell (0 outside the map).
    pub fn light(&self, x: u16, y: u16) -> u8 {
        self.index(x, y)
            .and_then(|i| self.lit.get(i).copied())
            .unwrap_or(0)
    }

    /// A scripted reveal (`RevealUnExplored`, message `0x1F9C`): the cells become explored, not
    /// visible (the engine runs the same routine and lets the result fade).
    pub fn reveal(&mut self, grid: &MapGrid, cell: Cell, range: u16) {
        self.observe(
            grid,
            Observer {
                cell,
                range,
                eye: EYE_REVEAL,
            },
            FogState::Explored,
        );
    }

    /// Run one observer's sight over the grid and mark what it sees as `mark`.
    pub fn observe(&mut self, grid: &MapGrid, o: Observer, mark: FogState) {
        let (ox, oy) = (o.cell.x, o.cell.y);
        // The own cell and its neighbours.
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                if let (Ok(x), Ok(y)) = (
                    u16::try_from(i32::from(ox) + dx),
                    u16::try_from(i32::from(oy) + dy),
                ) {
                    self.mark(x, y, mark);
                }
            }
        }
        let eye = grid.height(o.cell).wrapping_add(o.eye);
        let mut horizon = [HORIZON_FLOOR; BUCKETS];
        let range = i64::from(o.range);
        let limit = (range * range).max(2);
        let mut visit = |fog: &mut FogOfWar, dx: i64, dy: i64| {
            let (tx, ty) = (i64::from(ox) + dx, i64::from(oy) + dy);
            let (Ok(tx16), Ok(ty16)) = (u16::try_from(tx), u16::try_from(ty)) else {
                return;
            };
            if tx16 >= fog.side || ty16 >= fog.side || dx * dx + dy * dy >= limit {
                return;
            }
            let dist = i32::from(crate::buildings::engine_distance(
                o.cell,
                Cell::new(tx16, ty16),
            ))
            .max(1);
            let h = i32::from(grid.height(Cell::new(tx16, ty16)));
            let num = h - i32::from(eye);
            let (oxl, oyl) = (i64::from(ox), i64::from(oy));
            let centre = angle_bucket(oxl * 256, oyl * 256, tx * 256, ty * 256);
            let (from, to) = corner_buckets(oxl, oyl, tx, ty);
            let stored = horizon
                .get(usize::from(centre))
                .copied()
                .unwrap_or(HORIZON_FLOOR);
            if stored < (num + 100) / dist {
                let slope = num / dist;
                raise(&mut horizon, from, to, stored.max(slope));
                fog.mark(tx16, ty16, mark);
            }
        };
        for i in 1..=range {
            visit(self, i, 0);
            visit(self, -i, 0);
        }
        for j in 1..=range {
            for sign in [1i64, -1] {
                let dy = j * sign;
                visit(self, 0, dy);
                for i in 1..=range {
                    visit(self, i, dy);
                    visit(self, -i, dy);
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn angle_buckets_follow_the_octants() {
        // North (+y) is bucket 0, east 0x3f..., south 0x7f, west 0xbf (centre of each quadrant
        // edge), as the piecewise slope function gives them.
        assert_eq!(angle_bucket(0, 0, 0, 256), 0);
        assert_eq!(angle_bucket(0, 0, 256, 0), 0x3f);
        assert_eq!(angle_bucket(0, 0, 0, -256), 0x7f);
        assert_eq!(angle_bucket(0, 0, -256, 0), 0xbf);
        assert_eq!(angle_bucket(0, 0, 256, 256), 0x1f);
    }

    #[test]
    fn a_flat_map_is_seen_in_a_circle() {
        let grid = MapGrid::flat(64);
        let mut fog = FogOfWar::new(64);
        fog.update(
            &grid,
            &[Observer {
                cell: Cell::new(32, 32),
                range: 8,
                eye: EYE_FIGURE,
            }],
        );
        assert!(fog.is_visible(32, 32));
        assert!(fog.is_visible(38, 32));
        assert!(fog.is_visible(32, 25));
        assert!(!fog.is_visible(41, 32));
        assert!(!fog.is_visible(39, 39), "outside the circle");
        // A second pass without the observer remembers the cells.
        fog.update(&grid, &[]);
        assert!(!fog.is_visible(32, 32));
        assert!(fog.is_explored(32, 32));
        assert!(!fog.is_explored(60, 60));
    }

    #[test]
    fn the_rim_lights_three_cells_beyond_the_seen_ones_and_stays_explored() {
        let grid = MapGrid::flat(64);
        let mut fog = FogOfWar::new(64);
        let me = Observer {
            cell: Cell::new(32, 32),
            range: 8,
            eye: EYE_FIGURE,
        };
        fog.update(&grid, &[me]);
        // (39, 32) is the last seen cell on the row; the rim follows it by four-neighbour steps.
        assert!(fog.is_visible(39, 32));
        assert!(!fog.is_visible(40, 32));
        let light = fog.light_plane();
        let at = |x: usize, y: usize| light[y * 64 + x];
        assert_eq!(at(32, 32), LIGHT_SEEN);
        assert_eq!(at(40, 32), 0xC0);
        assert_eq!(at(41, 32), 0x80);
        assert_eq!(at(42, 32), 0x40);
        assert_eq!(at(43, 32), 0);
        assert!(at(42, 32) >= LIGHT_SHOWS_UNITS);
        // The rim is explored from now on; leaving keeps the levels until the timer runs out.
        assert!(fog.is_explored(42, 32));
        assert!(!fog.is_explored(43, 32));
        fog.update(&grid, &[]);
        assert!(!fog.is_visible(32, 32));
        assert_eq!(fog.light(32, 32), LIGHT_SEEN);
        assert_eq!(fog.light(42, 32), 0x40);
        assert_eq!(rim_level(1), 0xC0);
        assert_eq!(rim_level(3), 0x40);
    }

    /// NET-03: the engine's LAN mode (`0x0089A3B1`) restarts a cell's decay timer at `0x1E`
    /// instead of `0x96`, so a cell nobody sees starts to fade after 30 periods (three minutes of
    /// game time), not 150.
    #[test]
    fn a_lan_game_fades_a_cell_after_thirty_periods() {
        let grid = MapGrid::flat(64);
        let mut fog = FogOfWar::new(64);
        assert!(!fog.lan_mode());
        fog.set_lan_mode(true);
        assert!(fog.lan_mode());
        let me = Observer {
            cell: Cell::new(32, 32),
            range: 8,
            eye: EYE_FIGURE,
        };
        fog.update(&grid, &[me]);
        // The timer the pass started is the LAN one.
        assert_eq!(
            fog.timer.get(32 * 64 + 32).copied(),
            Some(LAN_DECAY_TIMER),
            "a seen LAN cell starts at 0x1E"
        );
        fog.update(&grid, &[]);
        let never = |_: u16, _: u16| false;
        // 29 periods of 60 ticks, handed over in passes of 5 ticks: nothing fades yet.
        for _ in 0..29 * 12 {
            fog.decay(5, 60, never);
        }
        assert_eq!(fog.light(32, 32), LIGHT_SEEN, "29 periods keep the level");
        // The 30th period empties the timer; from then on 16 per period, the rim first.
        fog.decay(60, 60, never);
        assert_eq!(fog.light(42, 32), LIGHT_EXPLORED);
        assert!(fog.light(32, 32) < LIGHT_SEEN);
        // The single player timer still keeps the same cell lit for 150 periods.
        let mut long = FogOfWar::new(64);
        long.update(&grid, &[me]);
        long.update(&grid, &[]);
        for _ in 0..29 * 12 {
            long.decay(5, 60, never);
        }
        long.decay(60, 60, never);
        assert_eq!(
            long.light(32, 32),
            LIGHT_SEEN,
            "the single game keeps its 0x96 timer"
        );
    }

    /// The LAN mode is sim state: it rides in the section (after the pending counter) and a
    /// section written before the byte reads as a single-player grid.
    #[test]
    fn the_lan_mode_rides_in_the_section() {
        let mut fog = FogOfWar::new(16);
        fog.set_lan_mode(true);
        let bytes = fog.encode();
        let back = FogOfWar::decode(&bytes).expect("the section decodes");
        assert!(back.lan_mode());
        assert_eq!(back, fog);
        // The byte before it: strip the new last byte -> a single-player grid.
        let older = &bytes[..bytes.len() - 1];
        let old = FogOfWar::decode(older).expect("a section before the byte decodes");
        assert!(!old.lan_mode());
        // A section whose LAN byte is not 0/1 is refused.
        let mut bad = bytes.clone();
        if let Some(last) = bad.last_mut() {
            *last = 2;
        }
        assert!(FogOfWar::decode(&bad).is_none());
    }

    #[test]
    fn an_unseen_cell_keeps_its_light_for_the_timer_then_fades_to_explored() {
        let grid = MapGrid::flat(64);
        let mut fog = FogOfWar::new(64);
        let me = Observer {
            cell: Cell::new(32, 32),
            range: 8,
            eye: EYE_FIGURE,
        };
        fog.update(&grid, &[me]);
        fog.update(&grid, &[]);
        let never = |_: u16, _: u16| false;
        // 149 periods of 60 ticks, handed over in passes of 5 ticks: nothing fades yet.
        for _ in 0..149 * 12 {
            fog.decay(5, 60, never);
        }
        assert_eq!(fog.light(32, 32), LIGHT_SEEN);
        // The 150th period empties the timer; from then on 16 per period, the outer cells first
        // (a cell waits while a neighbour is brighter by 0x3F or more).
        fog.decay(60, 60, never);
        assert_eq!(fog.light(42, 32), LIGHT_EXPLORED);
        assert!(fog.light(32, 32) < LIGHT_SEEN);
        for _ in 0..40 {
            fog.decay(60, 60, never);
        }
        assert_eq!(fog.light(32, 32), LIGHT_EXPLORED);
        assert!(fog.light(32, 32) < LIGHT_SHOWS_UNITS);
        // A cell held lit by its object (record flag 0x04) never fades.
        let mut held = FogOfWar::new(64);
        held.update(&grid, &[me]);
        held.update(&grid, &[]);
        let keep = |x: u16, y: u16| (x, y) == (34, 32);
        for _ in 0..200 {
            held.decay(60, 60, keep);
        }
        assert_eq!(held.light(34, 32), LIGHT_SEEN);
        assert_eq!(held.light(30, 32), LIGHT_EXPLORED);
    }

    #[test]
    fn a_section_without_the_planes_still_loads() {
        let grid = MapGrid::flat(40);
        let mut fog = FogOfWar::new(40);
        fog.reveal(&grid, Cell::new(10, 10), 4);
        let bytes = fog.encode();
        // The states' runs end where the trailer's tag stands.
        let (mut at, mut cells) = (2usize, 0usize);
        while cells < 40 * 40 {
            cells += usize::from(u16::from_le_bytes([bytes[at + 1], bytes[at + 2]]));
            at += 3;
        }
        assert_eq!(bytes[at], PLANES_TAG);
        let old = FogOfWar::decode(&bytes[..at]).unwrap();
        assert_eq!(old.state(10, 10), FogState::Explored);
        assert_eq!(old.light(10, 10), LIGHT_EXPLORED);
    }

    #[test]
    fn a_reveal_explores_without_seeing() {
        let grid = MapGrid::flat(32);
        let mut fog = FogOfWar::new(32);
        fog.reveal(&grid, Cell::new(10, 10), 5);
        assert_eq!(fog.state(10, 10), FogState::Explored);
        assert_eq!(fog.state(12, 10), FogState::Explored);
        assert_eq!(fog.state(20, 20), FogState::Unexplored);
    }

    #[test]
    fn the_fog_section_round_trips_and_refuses_a_short_plane() {
        let grid = MapGrid::flat(40);
        let mut fog = FogOfWar::new(40);
        fog.reveal(&grid, Cell::new(3, 4), 7);
        fog.update(
            &grid,
            &[Observer {
                cell: Cell::new(20, 20),
                range: 6,
                eye: EYE_FIGURE,
            }],
        );
        let bytes = fog.encode();
        assert_eq!(FogOfWar::decode(&bytes), Some(fog));
        // One byte less is a section written before the LAN mode (NET-03): it decodes, as a
        // single-player grid. A cut into the pending counter is refused, as before.
        let older =
            FogOfWar::decode(&bytes[..bytes.len() - 1]).expect("the section before the byte");
        assert!(!older.lan_mode());
        assert!(FogOfWar::decode(&bytes[..bytes.len() - 2]).is_none());
        let mut long = bytes.clone();
        long.push(0);
        assert!(FogOfWar::decode(&long).is_none());
        // A state outside the three classes is not guessed at.
        let mut bad = bytes;
        *bad.get_mut(2).unwrap() = 7;
        assert!(FogOfWar::decode(&bad).is_none());
    }

    #[test]
    fn sight_blends_day_and_night() {
        assert_eq!(sight_range(12, 6, 256), 12);
        assert_eq!(sight_range(12, 6, 0), 6);
        assert_eq!(sight_range(12, 6, 128), 9);
        assert_eq!(day_weight(0x8000), 256);
        assert_eq!(day_weight(0), 0);
    }
}
