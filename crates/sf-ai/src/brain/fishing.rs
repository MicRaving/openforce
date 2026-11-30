// SPDX-License-Identifier: GPL-3.0-or-later
//! The fishers' shore rule (AI-02-06, RTS-01-24).
//!
//! A fisher's hut works only where the engine's fisher search (0x006E98F0) succeeds: a fish
//! deposit within [`FISH_RADIUS`] of the hut, and by it, in the offset table's first
//! [`SHORE_TRIES`] cells, a shore cell (flag 0x800) with path bits, no work mark and the hut's
//! sector. The seat plans a fisher's hut by a fish it has seen whose shore the same search
//! finds, and sites the hut by that shore.

use sf_game::map::cell_flags as cf;
use sf_game::rts::fishing::{FISH_RADIUS, SHORE_TRIES};
use sf_game::rts::objects::Deposit;
use sf_game::Cell;

use super::dist;
use crate::observe::Observation;

/// The fish deposits further than this from the seat's home are not planned for (the board's
/// huts stand round the monument, and the catch is carried home).
const FISH_RANGE: u16 = 60;

/// The first shore cell by `fish` that a fisher of `sector` can stand on (0x006E98F0).
pub(super) fn shore_by(obs: &Observation, fish: Cell, sector: u16) -> Option<Cell> {
    let side = i32::from(obs.map_size);
    sf_game::spells::spiral()
        .iter()
        .take(SHORE_TRIES)
        .find_map(|&(dx, dy)| {
            let x = i32::from(fish.x) + i32::from(dx);
            let y = i32::from(fish.y) + i32::from(dy);
            if !(0..side).contains(&x) || !(0..side).contains(&y) {
                return None;
            }
            let cell = Cell::new(u16::try_from(x).ok()?, u16::try_from(y).ok()?);
            let c = obs.grid().cell(cell)?;
            (c.flags & cf::SHORE != 0
                && c.flags & cf::WORK == 0
                && c.path_bits != 0
                && c.sector == sector)
                .then_some(cell)
        })
}

/// The fish the seat has seen with the shore a fisher would stand on, nearest home first.
pub(super) fn fish_shores(obs: &Observation) -> Vec<(Cell, Cell)> {
    let sector = obs.sector_near(obs.home);
    let mut fish: Vec<Cell> = obs
        .memory
        .deposits
        .values()
        .filter(|d| d.deposit == Deposit::Fish && d.amount > 0)
        .map(|d| d.cell)
        .filter(|c| dist(*c, obs.home) <= FISH_RANGE)
        .collect();
    fish.sort_by_key(|c| (dist(*c, obs.home), c.x, c.y));
    fish.dedup();
    fish.into_iter()
        .take(12)
        .filter_map(|f| shore_by(obs, f, sector).map(|s| (f, s)))
        .collect()
}

/// Is a hut at `site` within the fisher's reach of `fish`?
pub(super) fn reaches(site: Cell, fish: Cell) -> bool {
    dist(site, fish) <= FISH_RADIUS
}
