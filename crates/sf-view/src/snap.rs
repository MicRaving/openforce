// SPDX-License-Identifier: GPL-3.0-or-later
//! The plain data the view traits hand out: snapshots of placed things, a figure's motion and
//! animation state. Small `Copy`/`Clone` structs; the renderer reads them and keeps nothing.

use crate::vocab::{building_flags, Cell};

/// The figure flags the renderer reads, as one enum. Each has a fixed bit in SpellForce 1's
/// figure flag word ([`DrawFlag::bit`], equal to `sf_game::figure::figure_flags`; a test in
/// `sf-game` guards it). A world with other bits answers [`crate::DrawFigure::flag`] itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DrawFlag {
    /// The creature is female (picks the female dress and voice).
    Female,
    /// A monster falling back.
    Retreating,
    /// The figure is speaking (the head moves).
    Talking,
    /// A dialog is open on the figure.
    ActiveDialog,
    /// The figure is dead.
    Dead,
    /// The figure is frozen (an effect holds its pose).
    Frozen,
}

impl DrawFlag {
    /// Every drawn flag.
    pub const ALL: [DrawFlag; 6] = [
        DrawFlag::Female,
        DrawFlag::Retreating,
        DrawFlag::Talking,
        DrawFlag::ActiveDialog,
        DrawFlag::Dead,
        DrawFlag::Frozen,
    ];

    /// The bit in SpellForce 1's figure flag word.
    pub const fn bit(self) -> u32 {
        match self {
            DrawFlag::Female => 0x0000_0800,
            DrawFlag::Retreating => 0x0000_2000,
            DrawFlag::Talking => 0x0040_0000,
            DrawFlag::ActiveDialog => 0x0008_0000,
            DrawFlag::Dead => 0x0000_0008,
            DrawFlag::Frozen => 0x0000_0100,
        }
    }
}

/// A figure's sub-cell motion: how far through its current step it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Motion {
    /// Ticks until the current step ends.
    pub countdown: u16,
    /// The step's length in ticks (0 when the figure stands).
    pub anim_length: u16,
    /// The cell the step starts on.
    pub from: Cell,
    /// The cell the step walks to (SpellForce 1: the figure's destination cell).
    pub to: Cell,
}

/// The key a world gives a figure's model; what it names (a unit id, a look hash) is the world's
/// own business, the asset lookup is game-specific.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModelKey(pub u32);

/// How alive a figure is, as the animation sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnimPhase {
    #[default]
    Alive,
    /// The death animation plays.
    Dying,
    /// The body lies.
    Corpse,
}

/// What a figure is doing, for choosing a clip. `job` and `flags` are opaque to the generic
/// renderer: the world's clip policy reads them (SpellForce 1 fills `job` with the job id and
/// `flags` with the job record's task byte; SpellForce 2 with its visual job and state bits).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimState {
    pub job: u16,
    pub phase: AnimPhase,
    /// The tick the current action started (0 when the world does not know).
    pub started_tick: u64,
    /// The tick it ends (0 when open ended).
    pub ends_tick: u64,
    /// Playback rate factor (1.0 = normal).
    pub speed: f32,
    /// The spell being cast, if any.
    pub spell: Option<u32>,
    pub flags: u32,
}

impl Default for AnimState {
    fn default() -> Self {
        Self {
            job: 0,
            phase: AnimPhase::Alive,
            started_tick: 0,
            ends_tick: 0,
            speed: 1.0,
            spell: None,
            flags: 0,
        }
    }
}

/// A building as the renderer reads it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BuildingSnap {
    /// The world's id of the building (SpellForce 1: the record's index).
    pub id: u32,
    pub kind: u32,
    pub cell: Cell,
    /// Rotation in the world's own unit (SpellForce 1: degrees, the record's angle word).
    pub angle: u16,
    pub owner: u16,
    /// [`building_flags`] bits.
    pub flags: u8,
    pub health: u16,
    pub race: u8,
    /// A builder is at work on it right now (drives the construction dust; the world answers
    /// from its own job rule, so the renderer holds none).
    pub being_built: bool,
    /// How many builders are at work on it right now (`being_built` is `builders > 0`; the
    /// dust's power grows with the count).
    pub builders: u16,
    /// The workers inside (drives the lantern's power).
    pub workers: u8,
    /// The health the building holds at full life (the burn rule reads the damage fraction).
    pub max_health: u16,
}

impl BuildingSnap {
    pub fn is_complete(&self) -> bool {
        self.flags & building_flags::COMPLETE != 0
    }

    pub fn is_standing(&self) -> bool {
        self.flags & building_flags::STANDING != 0
    }

    pub fn is_working(&self) -> bool {
        self.flags & building_flags::WORKING != 0
    }
}

/// A resource deposit as the renderer reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DepositSnap {
    pub id: u32,
    pub kind: u32,
    pub cell: Cell,
    pub angle: u16,
    /// What is left to gather.
    pub amount: u16,
    /// Cut down, mined out or otherwise spent (drawn as a stump or not at all).
    pub used: bool,
    /// A tree's growth in percent (100 grown; 0 for other kinds): drives the drawn size.
    pub size: u8,
}

/// A monument or bindstone slot as the renderer reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonumentSnap {
    pub id: u32,
    pub kind: u32,
    pub cell: Cell,
    pub angle: u16,
    pub owner: u16,
    /// The race the monument stands for, if it has one.
    pub race: Option<u8>,
    /// A production is in progress.
    pub producing: bool,
    /// A production is under way right now (its progress is past 0): the monument draws working.
    pub active: bool,
    /// What it produces right now is a hero: the monument draws summoning.
    pub summoning: bool,
}

/// A placed thing of any kind (scenery, a map object): a `u32` kind, a position and a rotation,
/// so a world with float placement (SpellForce 2) and one with cells (SpellForce 1) answer alike.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedSnap {
    pub id: u32,
    pub kind: u32,
    /// World units `[x, height, z]` (SpellForce 1: the cell centre, height from the grid).
    pub position: [f32; 3],
    /// Heading in radians.
    pub rotation: f32,
    pub scale: f32,
}

/// The ground a placed kind covers.
#[derive(Clone, Debug, PartialEq)]
pub enum FootprintMask {
    /// Cells relative to the anchor: `(dx, dy, bits)` (SpellForce 1's solid/apron bits).
    Grid(Vec<(i32, i32, u8)>),
    /// A convex hull in the anchor's frame (SpellForce 2), world units `[x, z]`.
    Hull(Vec<[f32; 2]>),
}
