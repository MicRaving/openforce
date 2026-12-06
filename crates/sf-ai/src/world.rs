// SPDX-License-Identifier: GPL-3.0-or-later
//! The seam between the computer player and the world it plays on.
//!
//! [`AiWorld`] is everything [`crate::Skirmish`] and [`crate::Observation`] ask of a world: the
//! seat's view ([`AiWorld::observe`]), the queries an observation forwards (placement, afford,
//! spells, the terrain), the edge that applies an [`crate::Command`], and the few clock and stream
//! calls the step loop makes. SpellForce 1's implementation is `impl AiWorld for sf_game::World`
//! in `sf1.rs`; another game implements the trait on a type of its own.

use sf_game::ai::FreeGameRaid;
use sf_game::rng::GameRng;
use sf_game::{Cell, MapGrid};

use crate::obs::{Knowledge, Memory, Observation, SeatSight, SpellOption};
use crate::Command;

/// A world a seat can play on.
pub trait AiWorld {
    /// Build the seat's view: run its sight pass, refresh its memory with what it sees, and
    /// collect its own state.
    fn observe<'a>(
        &'a self,
        owner: u16,
        race: u8,
        home: Cell,
        sight: &'a mut SeatSight,
        memory: &'a mut Memory,
        knowledge: Knowledge,
    ) -> Observation<'a>
    where
        Self: Sized;

    /// The terrain (sectors, heights, passability): open knowledge.
    fn grid(&self) -> &MapGrid;
    /// Whether a building of `kind` may stand at `cell` now.
    fn site_free(&self, kind: u8, cell: Cell) -> bool;
    /// What keeps a site from standing, for the notes.
    fn site_blocker(&self, kind: u8, cell: Cell) -> Option<&'static str>;
    /// Whether `owner`'s stock pays a building.
    fn can_afford_building(&self, owner: u16, kind: u8) -> bool;
    /// Whether the building's requirement stands (the plan is blocked by goods alone).
    fn requirement_met(&self, owner: u16, kind: u8) -> bool;
    /// The standing place in front of a monument where the avatar claims it.
    fn claim_spot(&self, avatar: u16, object: u16) -> Option<Cell>;
    /// The castable spells of `caster`.
    fn spells_of(&self, caster: u16) -> Vec<SpellOption>;
    /// The owner and the cell of a figure, if it exists.
    fn figure_place(&self, index: u16) -> Option<(u16, Cell)>;
    /// Whether `caster` may cast `spell` on `target` now (mana, recharge, range).
    fn can_cast(&self, caster: u16, spell: u16, target: u16) -> bool;

    /// The edge: apply one command of seat `owner`; `false` when the world refuses it.
    fn apply(&mut self, owner: u16, command: &Command) -> bool;

    /// The sim tick.
    fn tick(&self) -> u64;
    /// The map's side in cells.
    fn map_size(&self) -> u16;
    /// The free game's raid constants.
    fn free_raid(&self) -> FreeGameRaid;
    /// The avatar's figure of `owner`.
    fn avatar_of(&self, owner: u16) -> Option<u16>;
    /// Replace the sim's random stream (the match seed's).
    fn set_stream(&mut self, rng: GameRng);
    /// One draw of the sim's stream, a word of 0..=`u16::MAX`.
    fn draw(&mut self) -> u16;
    /// Keep a fog grid for every seat in `owners`.
    fn watch_seats(&mut self, owners: &[u16]);
}
