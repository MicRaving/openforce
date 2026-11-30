// SPDX-License-Identifier: GPL-3.0-or-later
//! The building upgrades in a save (RTS-01-37, SAVE-01-13): the per-player upgrade list and the
//! per-building countdowns.
//!
//! - The list lives in the player record of chunk `0x15` v23 (`+0x165`, writer 0x006A4720): a
//!   `u16` count, then `{u16 id, u8 flag}` entries (flag 0 pending, 1 learned).
//! - The countdowns are the building tool box's map `+0xCB2E`, written by the building
//!   writer 0x006C7F10 as its own chunk `0x32` v3: per running upgrade `{u16 building,
//!   u16 upgrade, u16 ticks left, u16 summons}` (the map key, then the six value bytes
//!   0x006D6F50 writes), no count word.

use std::collections::BTreeMap;

use sf_game::rts::upgrades::BuildingUpgrade;

/// The countdown map's chunk id (the second chunk the building writer opens).
pub(crate) const CHUNK_COUNTDOWNS: u16 = 0x32;

fn word(b: &[u8], at: usize) -> Option<u16> {
    let lo = *b.get(at)?;
    let hi = *b.get(at + 1)?;
    Some(u16::from_le_bytes([lo, hi]))
}

/// The upgrade list in the span `(count word start, end)` of a players payload.
pub(crate) fn read_list(payload: &[u8], span: (usize, usize)) -> BTreeMap<u16, u8> {
    let mut out = BTreeMap::new();
    let n = word(payload, span.0).map_or(0, usize::from);
    for k in 0..n {
        let at = span.0 + 2 + k * 3;
        if at + 3 > span.1 {
            break;
        }
        if let (Some(id), Some(flag)) = (word(payload, at), payload.get(at + 2)) {
            out.insert(id, *flag);
        }
    }
    out
}

/// The bytes of an upgrade list: the count word and the entries, in id order.
pub(crate) fn write_list(list: &BTreeMap<u16, u8>) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + list.len() * 3);
    out.extend_from_slice(&u16::try_from(list.len()).unwrap_or(u16::MAX).to_le_bytes());
    for (id, flag) in list {
        out.extend_from_slice(&id.to_le_bytes());
        out.push(*flag);
    }
    out
}

/// The running upgrades of chunk `0x32`, by building.
pub(crate) fn read_countdowns(payload: &[u8]) -> BTreeMap<u16, BuildingUpgrade> {
    let mut out = BTreeMap::new();
    for e in payload.as_chunks::<8>().0 {
        if let (Some(building), Some(upgrade), Some(ticks), Some(summons)) =
            (word(e, 0), word(e, 2), word(e, 4), word(e, 6))
        {
            out.insert(
                building,
                BuildingUpgrade {
                    upgrade,
                    ticks,
                    summons: u8::try_from(summons).unwrap_or(u8::MAX),
                },
            );
        }
    }
    out
}

/// The bytes of chunk `0x32` for the running upgrades.
pub(crate) fn write_countdowns(running: &BTreeMap<u16, BuildingUpgrade>) -> Vec<u8> {
    let mut out = Vec::with_capacity(running.len() * 8);
    for (building, u) in running {
        out.extend_from_slice(&building.to_le_bytes());
        out.extend_from_slice(&u.upgrade.to_le_bytes());
        out.extend_from_slice(&u.ticks.to_le_bytes());
        out.extend_from_slice(&u16::from(u.summons).to_le_bytes());
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_list_and_the_countdowns_round_trip() {
        let list = BTreeMap::from([(1u16, 0u8), (43, 1)]);
        let bytes = write_list(&list);
        assert_eq!(read_list(&bytes, (0, bytes.len())), list);
        let running = BTreeMap::from([(
            12u16,
            BuildingUpgrade {
                upgrade: 1,
                ticks: 900,
                summons: 7,
            },
        )]);
        assert_eq!(read_countdowns(&write_countdowns(&running)), running);
    }
}
