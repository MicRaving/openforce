// SPDX-License-Identifier: GPL-3.0-or-later
//! The vocabulary both games share, moved verbatim from `sf-game`.

/// Simulation ticks per second (CORE-01-01).
pub const TICKS_PER_SECOND: u32 = 10;

/// The owner byte of "nobody" in a building or object record.
pub const NO_OWNER: u16 = 0xFFFF;

/// World units between two grid cells in the renderer's space (`sf_render::std_camera::CELL_SIZE`;
/// the render crate keeps its own constant, a test in `sf-render` may compare them).
pub const CELL_SIZE: f32 = 1.4;

/// World units per raw height step of SpellForce 1's grid (`sf_render::std_camera::HEIGHT_UNIT`).
pub const HEIGHT_UNIT: f32 = 0.01;

/// A grid cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Cell {
    pub x: u16,
    pub y: u16,
}

impl Cell {
    pub const fn new(x: u16, y: u16) -> Self {
        Self { x, y }
    }

    /// The neighbour in `direction`, if it is on the u16 grid.
    pub fn step(self, direction: Direction) -> Option<Cell> {
        let (dx, dy) = direction.delta();
        let x = u16::try_from(i32::from(self.x) + dx).ok()?;
        let y = u16::try_from(i32::from(self.y) + dy).ok()?;
        Some(Cell { x, y })
    }
}

/// A grid direction, 0..=7. 0 = +x, then counter-clockwise in screen terms: 1 = (+x,-y), 2 = -y,
/// 3 = (-x,-y), 4 = -x, 5 = (-x,+y), 6 = +y, 7 = (+x,+y). Odd directions are diagonals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Direction(u8);

impl Direction {
    /// A direction from any byte; only the low three bits count.
    pub const fn new(d: u8) -> Self {
        Self(d & 7)
    }

    pub const fn index(self) -> u8 {
        self.0
    }

    pub const fn is_diagonal(self) -> bool {
        self.0 & 1 == 1
    }

    pub const fn opposite(self) -> Self {
        Self::new(self.0 + 4)
    }

    /// Turn by `steps` eighths (positive = +1 direction index).
    pub const fn turned(self, steps: i8) -> Self {
        Self::new((self.0 as i8).wrapping_add(steps) as u8)
    }

    /// The cell offset of one step.
    pub const fn delta(self) -> (i32, i32) {
        let dx = match self.0 {
            7 | 0 | 1 => 1,
            3..=5 => -1,
            _ => 0,
        };
        let dy = match self.0 {
            5..=7 => 1,
            1..=3 => -1,
            _ => 0,
        };
        (dx, dy)
    }
}

/// What the player knows of a cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FogState {
    Unexplored,
    Explored,
    Visible,
}

/// How the player's side regards a figure (0x009687AF, from 0x006FEA22 and 0x006FEC73): the
/// minimap colours its dots by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// The relation is positive.
    Friendly,
    /// The relation is zero.
    Neutral,
    /// Another clan's figure, or a negative relation.
    Hostile,
}

/// Ticks in one game day.
pub const DAY_TICKS: u64 = 14_400;

/// The tick offset of tick 0: 07:00.
pub const DAY_OFFSET: u64 = 4_200;

/// A fixed hour and minute that stops the clock (the engine's +0x18/+0x19, 0xFF = running).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedTime {
    pub hour: u8,
    pub minute: u8,
}

/// The day as a 16-bit fraction (0 = midnight).
pub fn day_fraction(tick: u64, fixed: Option<FixedTime>) -> u16 {
    let raw = match fixed {
        Some(t) => (u64::from(t.minute) + u64::from(t.hour) * 60) * 0x9_FFF6,
        None => ((tick + DAY_OFFSET) % DAY_TICKS) * 0xFFFF,
    };
    ((raw / DAY_TICKS) & 0xFFFF) as u16
}

/// The day as a fraction `0..1` between two ticks, for the drawn picture alone (ours,
/// RENDER-01-71): `alpha` is how far the frame stands into the next tick. The sim reads
/// [`day_fraction`].
pub fn day_fraction_between(tick: u64, alpha: f32) -> f32 {
    let into = ((tick + DAY_OFFSET) % DAY_TICKS) as f64 + f64::from(alpha.clamp(0.0, 1.0));
    ((into / DAY_TICKS as f64).fract()) as f32
}

/// Cell flag bits the renderer reads (the normalised subset: every world's impl maps its own
/// bits onto these; SpellForce 1's values are `sf_game::map::cell_flags`, MAP-01-03).
pub mod cell_flags {
    pub const BLOCKED: u16 = 0x0004;
    pub const WATER: u16 = 0x0040;
}

/// Building flag bits (record `@8`): 1 complete, 2 standing [T-001 saves: 3 complete, 2 under
/// construction].
pub mod building_flags {
    pub const COMPLETE: u8 = 1;
    pub const STANDING: u8 = 2;
    /// Set while a production worker works in it (0x006C85A0 / 0x006C6170 with 4).
    pub const WORKING: u8 = 4;
}

/// Formation constants.
pub mod formation {
    /// The kinds of formation, the byte `+0x23` of the record and the second field of command
    /// 0xFC8 (FORMATION-01-03).
    pub mod kind {
        /// Keep the shape the members have now (the small formation button, the AI's formations).
        pub const LOOSE: u8 = 1;
        pub const CIRCLE: u8 = 2;
        pub const TWO_ROWS: u8 = 3;
        pub const SEMICIRCLE: u8 = 4;
        pub const BLOCK: u8 = 5;
    }
}
