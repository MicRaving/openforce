// SPDX-License-Identifier: GPL-3.0-or-later
//! Deterministic hashing.
//!
//! The simulation and the scenario runner hash state with FNV-1a (64-bit). It is chosen
//! for three properties that matter here, not for speed: no platform dependence, no
//! allocation, and — with the wrapping operations below — identical results in debug and
//! release builds. (A literal overflow would panic in debug, hence `wrapping_*`.)

/// FNV-1a, 64-bit. `format!("{h:016x}")` is the canonical display form.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut h = OFFSET_BASIS;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(PRIME);
    }
    h
}

/// The hash of one replayable run. Equality means byte-identical decisions; a difference
/// is a determinism defect and is never retried away.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct ReplayHash(pub u64);

impl ReplayHash {
    pub fn as_u64(self) -> u64 {
        self.0
    }
}

impl fmt::Display for ReplayHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

impl From<u64> for ReplayHash {
    fn from(v: u64) -> Self {
        Self(v)
    }
}

use std::fmt;
