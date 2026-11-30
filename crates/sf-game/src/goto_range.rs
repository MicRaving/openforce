// SPDX-License-Identifier: GPL-3.0-or-later
//! The range of a script goto (`CGdFigureToolBox::DoCmdScriptGoto`, 0x006FD07C; CUTSCENE-01-18).
//!
//! `Goto{X, Y, NpcId, Range}` does not walk to the cell itself when the range is not 0. The
//! engine searches for a walkable field within the range of the cell and walks the figure to the
//! first one it finds, so a cell held by a figure that stays put, a closed cell or a cell in
//! another sector is evaded instead of ending the walk. With no such field the command is refused
//! (its log names "No walkable field found") and nothing is ordered.
//!
//! The search order is the engine's cell-offset table (0x006C1BA0, see [`crate::spells::spiral`]):
//! the first `(2r + 1)^2` entries are the square of radius `r`, so the table order is the square's
//! order. A field qualifies when it lies on the map, has path bits, has no work mark (0x100), lies in
//! the walker's sector and holds no figure that stays put; a walker's own cell qualifies (the same
//! lenient rule as the idle nudge, AI-01-08).

use crate::figure::Cell;
use crate::path::Occupant;
use crate::world::World;

/// Cell flag: a work mark (0x100), the cell is taken by a building worker.
const WORK_MARK: u16 = 0x0100;

impl World {
    /// The cell a script goto of range `range` to `centre` walks to for figure `index`: `centre`
    /// itself when the range is 0, else the first qualifying field of the square of that radius.
    /// `None` when no field qualifies or the figure does not exist.
    pub fn script_goto_target(&self, index: u16, centre: Cell, range: u16) -> Option<Cell> {
        if range == 0 {
            return Some(centre);
        }
        let own = self.figure(index)?.cell;
        let sector = self.grid.sector(own);
        let occupants = self.occupants(index);
        let size = i32::from(self.grid.size());
        let radius = usize::from(range);
        let count = 4 * radius * (radius + 1) + 1;
        for &(dx, dy) in crate::spells::spiral().iter().take(count) {
            let x = i32::from(centre.x) + i32::from(dx);
            let y = i32::from(centre.y) + i32::from(dy);
            if x < 0 || y < 0 || x >= size || y >= size {
                continue;
            }
            let cell = Cell::new(x as u16, y as u16);
            let Some(state) = self.grid.cell(cell) else {
                continue;
            };
            if state.path_bits == 0 || state.flags & WORK_MARK != 0 || state.sector != sector {
                continue;
            }
            if occupants.get(&cell) == Some(&Occupant::Stationary) {
                continue;
            }
            return Some(cell);
        }
        None
    }
}
