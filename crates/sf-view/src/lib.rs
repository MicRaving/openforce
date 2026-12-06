// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-view - the read-only view of a game world.
//!
//! Layer 2 (`docs/ARCHITECTURE.md` 2), no dependencies. The renderer, the screen framework and the
//! computer player read a world through the small traits here, so that SpellForce 1's world
//! (`sf_game::World`, implemented in `sf-game/src/view.rs`) and SpellForce 2's world implement the
//! same surface. The crate also holds the vocabulary both worlds share: the grid [`Cell`], the
//! eight [`Direction`]s, the time of day, a few flag bits.
//!
//! The vocabulary was moved here verbatim from `sf-game`, which re-exports every item at its old
//! path (`sf_game::Cell`, `sf_game::daytime::DAY_TICKS`, ...), so SpellForce 1 code is unchanged.
//!
//! # Iterators in traits
//!
//! The workspace's `rust-version` is far above 1.75, so list accessors return `impl Iterator`
//! (return-position `impl Trait` in traits) and not `Box<dyn Iterator>`: no allocation per call,
//! and a slab-backed world can lend its storage. The price is that [`RenderWorld`], [`PlacedView`]
//! and [`TerrainView`] are used through generics (`fn f<W: RenderWorld + ?Sized>(w: &W)`), never as
//! `dyn`. [`FogView`] has no such method and stays object safe (`&dyn FogView`).

mod snap;
mod traits;
mod vocab;

pub use snap::{
    AnimPhase, AnimState, BuildingSnap, DepositSnap, DrawFlag, FootprintMask, ModelKey,
    MonumentSnap, Motion, PlacedSnap,
};
pub use traits::{DrawFigure, FogView, PlacedView, RenderWorld, TerrainView};
pub use vocab::{
    building_flags, cell_flags, day_fraction, day_fraction_between, formation, Cell, Direction,
    FixedTime, FogState, Standing, CELL_SIZE, DAY_OFFSET, DAY_TICKS, HEIGHT_UNIT, NO_OWNER,
    TICKS_PER_SECOND,
};
