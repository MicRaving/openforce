// SPDX-License-Identifier: GPL-3.0-or-later
//! The per-player statistics counters in a save (chunk `0x05` v3, SAVE-01, UI-01-91c).
//!
//! The engine's table of player records (singleton, global `0x00D49FEC`) is written by
//! `0x0074CD30` and read by `0x0074CBF0`: a `u16` count, then for each player, in player order,
//! the `u16` player id and the record's 64 bytes (the record's `+0x14 .. +0x54`): sixteen
//! little-endian `u32`s, in this order:
//!
//! | word | record | meaning |
//! |---|---|---|
//! | 0 | `+0x14` | lobby team |
//! | 1 | `+0x18` | lobby slot |
//! | 2..=8 | `+0x1C..+0x34` | goods delivered: Wood, Stone, Iron, Moonsilver, Aria, Lenya, Food |
//! | 9 | `+0x38` | units created |
//! | 10 | `+0x3C` | units lost |
//! | 11 | `+0x40` | defeated units, 16.16 fixed point |
//! | 12 | `+0x44` | buildings produced |
//! | 13 | `+0x48` | buildings lost |
//! | 14 | `+0x4C` | buildings destroyed |
//! | 15 | `+0x50` | largest army |

use sf_game::player_stats::{PlayerStats, PlayerStatsTable};

/// The chunk id (its version is [`VERSION`]).
pub(crate) const CHUNK: u16 = 0x05;
/// The chunk version the engine writes.
pub(crate) const VERSION: u16 = 3;

const RECORD: usize = 64;

fn word(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([
        *s.first()?,
        *s.get(1)?,
        *s.get(2)?,
        *s.get(3)?,
    ]))
}

/// The counters of a chunk payload. A short or damaged payload yields the players read so far.
pub(crate) fn read(payload: &[u8]) -> PlayerStatsTable {
    let mut table = PlayerStatsTable::default();
    let Some(count) = payload
        .get(..2)
        .and_then(|b| Some(u16::from_le_bytes([*b.first()?, *b.get(1)?])))
    else {
        return table;
    };
    let mut at = 2usize;
    for _ in 0..count {
        let Some(id) = payload
            .get(at..at + 2)
            .and_then(|b| Some(u16::from_le_bytes([*b.first()?, *b.get(1)?])))
        else {
            break;
        };
        let rec = at + 2;
        let w = |i: usize| word(payload, rec + i * 4);
        let (Some(team), Some(slot)) = (w(0), w(1)) else {
            break;
        };
        let mut resources = [0u32; 7];
        for (i, r) in resources.iter_mut().enumerate() {
            *r = w(2 + i).unwrap_or(0);
        }
        let (Some(created), Some(lost), Some(defeated), Some(produced)) =
            (w(9), w(10), w(11), w(12))
        else {
            break;
        };
        let (Some(b_lost), Some(b_destroyed), Some(army)) = (w(13), w(14), w(15)) else {
            break;
        };
        let stats = PlayerStats {
            resources,
            created_units: created,
            lost_units: lost,
            defeated_credit: u64::from(defeated),
            buildings_produced: produced,
            buildings_lost: b_lost,
            buildings_destroyed: b_destroyed,
            largest_army: army,
            lobby_team: team,
            lobby_slot: slot,
        };
        // A record that holds the start values only (the human's lobby team 100, everything else
        // 0) is the record the engine's avatar placement created (0x006BA730, SAVE-01-T27), and
        // our start writes the same one (`World::start_player_stats`), so it is kept: the loaded
        // world and the world that never left agree on it. An unchanged save still writes its
        // source bytes, because the record reproduces the file's own words.
        table.set(id, stats);
        at = rec + RECORD;
    }
    table
}

/// The bytes of the chunk for a table, players in id order.
pub(crate) fn write(table: &PlayerStatsTable) -> Vec<u8> {
    let players: Vec<(u16, &PlayerStats)> = table.iter().collect();
    let mut out = Vec::with_capacity(2 + players.len() * (2 + RECORD));
    out.extend_from_slice(
        &u16::try_from(players.len())
            .unwrap_or(u16::MAX)
            .to_le_bytes(),
    );
    for (id, s) in players {
        out.extend_from_slice(&id.to_le_bytes());
        let defeated = u32::try_from(s.defeated_credit).unwrap_or(u32::MAX);
        let mut words = vec![s.lobby_team, s.lobby_slot];
        words.extend_from_slice(&s.resources);
        words.extend_from_slice(&[
            s.created_units,
            s.lost_units,
            defeated,
            s.buildings_produced,
            s.buildings_lost,
            s.buildings_destroyed,
            s.largest_army,
        ]);
        for w in words {
            out.extend_from_slice(&w.to_le_bytes());
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn sample() -> PlayerStatsTable {
        let mut t = PlayerStatsTable::default();
        t.set(
            1,
            PlayerStats {
                resources: [10, 20, 30, 40, 50, 60, 70],
                created_units: 5,
                lost_units: 2,
                defeated_credit: 3 * 65_536 + 32_768,
                buildings_produced: 4,
                buildings_lost: 1,
                buildings_destroyed: 2,
                largest_army: 9,
                lobby_team: 1,
                lobby_slot: 0,
            },
        );
        t.set(
            3,
            PlayerStats {
                created_units: 1,
                ..PlayerStats::default()
            },
        );
        t
    }

    #[test]
    fn the_table_round_trips_and_has_the_engines_size() {
        let bytes = write(&sample());
        assert_eq!(bytes.len(), 2 + 2 * (2 + 64));
        let back = read(&bytes);
        assert_eq!(back.get(1), sample().get(1));
        assert_eq!(back.get(3), sample().get(3));
        assert_eq!(write(&back), bytes);
    }

    #[test]
    fn an_empty_table_is_the_engines_two_zero_bytes() {
        // 0x0074CD30 writes the u16 count first, so an empty map is `00 00`, not an empty chunk
        // (the loader 0x0074CBF0 reads the count unconditionally).
        let bytes = write(&PlayerStatsTable::default());
        assert_eq!(bytes, [0u8, 0]);
        assert_eq!(read(&bytes).iter().count(), 0);
    }

    #[test]
    fn the_layout_is_the_engines() {
        let bytes = write(&sample());
        // count, id 1, then the first record's words: team, slot, wood, ...
        assert_eq!(&bytes[..4], &[2, 0, 1, 0]);
        assert_eq!(word(&bytes, 4 + 2 * 4), Some(10)); // wood = word 2
        assert_eq!(word(&bytes, 4 + 8 * 4), Some(70)); // food = word 8
        assert_eq!(word(&bytes, 4 + 9 * 4), Some(5)); // created = word 9
        assert_eq!(word(&bytes, 4 + 11 * 4), Some(3 * 65_536 + 32_768)); // defeated
        assert_eq!(word(&bytes, 4 + 15 * 4), Some(9)); // largest army = word 15
    }

    #[test]
    fn a_short_payload_reads_what_is_whole() {
        let bytes = write(&sample());
        let cut = &bytes[..bytes.len() - 10];
        let t = read(cut);
        assert!(t.get(1).is_some());
        assert!(t.get(3).is_none());
        assert_eq!(read(&[]).iter().count(), 0);
    }
}
