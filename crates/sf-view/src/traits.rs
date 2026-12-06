// SPDX-License-Identifier: GPL-3.0-or-later
//! The traits a world implements for the renderer, the UI and the computer player.

use crate::snap::{
    AnimState, BuildingSnap, DepositSnap, DrawFlag, FootprintMask, ModelKey, MonumentSnap, Motion,
    PlacedSnap,
};
use crate::vocab::{Cell, Direction, FogState, HEIGHT_UNIT};

/// The terrain as the renderer and the water pass read it. A cell argument off the world answers
/// the neutral value (0, no flags); [`TerrainView::contains`] tells the two apart.
///
/// Read these through generics, never `dyn`: the terrain builders call them per cell.
pub trait TerrainView {
    /// Cells along x.
    fn width(&self) -> u16;
    /// Cells along the other horizontal axis (SpellForce 1 answers its `size` for both).
    fn depth(&self) -> u16;
    /// Cells per side of a square world (SpellForce 1's `MapGrid::size`); a rectangular world
    /// answers its longer side.
    fn size(&self) -> u16 {
        self.width().max(self.depth())
    }
    /// Whether the cell lies on the world.
    fn contains(&self, c: Cell) -> bool;
    /// The raw height step (SpellForce 1's unit; [`HEIGHT_UNIT`] world units each).
    fn height(&self, c: Cell) -> u16;
    /// The ground height of a cell in world units: SpellForce 1 `height * HEIGHT_UNIT`,
    /// SpellForce 2 its float height.
    fn ground_y(&self, c: Cell) -> f32 {
        f32::from(self.height(c)) * HEIGHT_UNIT
    }
    /// The ground height at a world position (x, z in world units).
    fn ground_at(&self, x: f32, z: f32) -> f32;
    /// Normalised flag bits: [`crate::cell_flags::WATER`], [`crate::cell_flags::BLOCKED`].
    fn flags(&self, c: Cell) -> u16;
    /// The ground tile index of a cell.
    fn tile(&self, c: Cell) -> u16;
}

/// The placed things of a world: buildings, deposits, monuments, scenery.
pub trait PlacedView {
    fn buildings(&self) -> impl Iterator<Item = BuildingSnap> + '_;
    fn deposits(&self) -> impl Iterator<Item = DepositSnap> + '_;
    fn monuments(&self) -> impl Iterator<Item = MonumentSnap> + '_;
    /// The deposit standing on a cell.
    fn deposit_at(&self, c: Cell) -> Option<DepositSnap>;
    /// The placed things (scenery, map objects) inside the rectangle `[min, max]` in world units
    /// `(x, z)`, corners inclusive.
    fn objects_in(&self, min: [f32; 2], max: [f32; 2]) -> impl Iterator<Item = PlacedSnap> + '_;
    /// What an object kind covers at an angle, if it covers anything.
    fn footprint_of(&self, kind: u32, angle: u16) -> Option<FootprintMask>;
    /// What a building kind covers at an angle, if it covers anything.
    fn building_footprint_of(&self, kind: u32, angle: u16) -> Option<FootprintMask>;
    /// How far the drawn building body sits from its anchor cell, in cells `(dx, dy)`, turned by
    /// `angle`: the footprint's mesh offset. `(0, 0)` for a kind without a valid footprint.
    /// What a placed deposit kind that the world holds no entry for stands for: `None` when the
    /// world lists its deposits and the kind is spent (nothing to draw), else the kind's full
    /// amount (0 when unknown).
    fn unlisted_deposit_amount(&self, kind: u32) -> Option<u16> {
        let _ = kind;
        None
    }
    /// The tick a fallen building's body is taken away (it sinks and breaks up until then);
    /// `None` while the building stands or is gone.
    fn demolition_due(&self, id: u32) -> Option<u64> {
        let _ = id;
        None
    }
    fn building_mesh_offset(&self, kind: u32, angle: u16) -> (f32, f32) {
        let _ = (kind, angle);
        (0.0, 0.0)
    }
}

/// What one seat knows of the map. Object safe: `&dyn FogView` is fine.
pub trait FogView {
    /// The state of a cell (`Unexplored` outside the world).
    fn state(&self, c: Cell) -> FogState;
    /// The lit level per cell, row by row: what the fog veil and the minimap upload.
    fn light_plane(&self) -> Vec<u8>;
}

/// What the renderer reads from one figure; implemented for the world's figure type, no copy.
pub trait DrawFigure {
    fn owner(&self) -> u16;
    fn cell(&self) -> Cell;
    fn direction(&self) -> Direction;
    fn motion(&self) -> Motion;
    /// The drawn size factor (1.0 = normal).
    fn scale(&self) -> f32;
    fn model(&self) -> ModelKey;
    fn flag(&self, f: DrawFlag) -> bool;
    /// What the figure is doing; the world's clip policy reads it, the generic code does not.
    fn anim(&self) -> AnimState;
}

/// A whole world, as the renderer reads it.
pub trait RenderWorld: TerrainView + PlacedView {
    type Fig: DrawFigure;
    /// The simulation tick.
    fn tick(&self) -> u64;
    /// Every live figure with its index, ascending.
    fn figures(&self) -> impl Iterator<Item = (u16, &Self::Fig)> + '_;
    /// What a seat knows of the map; `None` without fog.
    fn fog(&self, seat: u16) -> Option<&dyn FogView>;
    /// The body-mesh variant a figure of `owner` draws with.
    fn body_colour(&self, owner: u16) -> u8;
    /// The engine building kind the art is keyed by (a mod race's building maps to its base).
    fn engine_building(&self, kind: u8) -> u16;
    /// The engine race the art is keyed by.
    fn engine_race(&self, race: u8) -> u8;
}
