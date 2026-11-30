// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-core — the foundation crate: errors, deterministic hashing, fixed-step time.
//!
//! Layer 0 in the workspace layering (`docs/ARCHITECTURE.md` §2): depends on nothing
//! internal. Nothing in this crate touches the filesystem, the clock, or the simulator, except
//! the opt-in read audit (`audit`, `OPENFORCE_READ_AUDIT`), a debugging aid that writes its own log.

pub mod audit;
pub mod error;
pub mod hash;
pub mod tick;

pub use error::{Error, ErrorKind, R};
pub use hash::{fnv1a64, ReplayHash};
pub use tick::{Tick, TickClock, TicksPerSecond};

/// Project identifier used in hashed/replayed artefacts so a hash from another product
/// can never collide with ours.
pub const PRODUCT: &str = "openforce";
