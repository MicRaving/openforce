// SPDX-License-Identifier: GPL-3.0-or-later
//! Every seat of a free-game map plays the race its player chose (docs/spec/FACTION-02.md, ours).
//!
//! The original has no race per player: a player's race is the monument it holds (FACTION-02-2).
//! The lobby lets every seat choose any shipped race or any enabled mod race, independent of its
//! start (owner 2026-12-21); at load the monument the seat plays from ([`seat_monuments`],
//! FACTION-02-3) is re-kinded to the chosen race's monument kind ([`rekind_seats`], [`apply`]).
//!
//! Everything here is a pure function of the map's records and the seats' choices, never of the
//! simulation's RNG: two machines with the same setup re-kind the same monuments, and a save
//! re-kinds the map from its own object table ([`saved_rekinds`]).

use crate::rts::catalog::RtsCatalog;
use crate::rts::objects::{monument_race, LEGACY_MOD_MONUMENT_KINDS, MOD_MONUMENT_KINDS};

/// A mod race a seat may choose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModMonument {
    /// The race (2022 `CreoID`, > 6).
    pub race: u8,
    /// Its monument kind (a mod kind, never `0x303..=0x309`).
    pub kind: u16,
    /// Its name's text id (its 2022 `StringID`), when the race table names one.
    pub label: Option<u16>,
}

/// One monument of a map: `(x, y, kind)`.
pub type MonumentAt = (u16, u16, u16);

/// One start marker of a map: `(x, y, label text id)`.
pub type SeatAt = (u16, u16, u16);

/// One re-kinded monument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rekind {
    pub x: u16,
    pub y: u16,
    /// The kind the map placed.
    pub from: u16,
    /// The chosen race's kind.
    pub to: u16,
}

/// How far a start whose label names no race looks for its monument (FACTION-02-3, rule 2).
pub const UNLABELLED_REACH: u16 = 64;

/// The engine's race of a start label (1048..=1053; the "Humans n" labels 1054..=1056 of the RPG
/// maps are human), as the free-game screen reads it (`sf_ui::freegame::race_of_label`).
pub fn label_race(label: u16) -> Option<u8> {
    match label {
        1048 | 1054..=1056 => Some(1),
        1049 => Some(2),
        1050 => Some(3),
        1051 => Some(5),
        1052 => Some(4),
        1053 => Some(6),
        _ => None,
    }
}

/// The shipped monument kind of an engine race (the inverse of [`monument_race`]).
pub fn shipped_monument(race: u8) -> Option<u16> {
    (0x303..=0x308u16).find(|k| monument_race(*k) == Some(race))
}

/// Whether a special of this kind is a race's monument (a shipped race's or a mod race's), the
/// kinds a seat may play from.
pub fn race_monument(kind: u16) -> bool {
    monument_race(kind).is_some()
        || MOD_MONUMENT_KINDS.contains(&kind)
        || LEGACY_MOD_MONUMENT_KINDS.contains(&kind)
}

/// The mod races of a catalogue, in race order: every race-table row that is not a shipped race
/// and names a monument kind of its own. `label` answers a race's 2022 `StringID`.
pub fn mod_monuments(catalog: &RtsCatalog, label: impl Fn(u8) -> Option<u16>) -> Vec<ModMonument> {
    catalog
        .race_defs
        .values()
        .filter(|d| d.race > 6 && d.monument != 0 && race_monument(d.monument))
        .filter(|d| monument_race(d.monument).is_none())
        .map(|d| ModMonument {
            race: d.race,
            kind: d.monument,
            label: label(d.race),
        })
        .collect()
}

/// The monument kind a seat that chose `race` plays from: a shipped race's (1..=6) or a mod
/// race's of `mods`.
pub fn monument_of_race(race: u8, mods: &[ModMonument]) -> Option<u16> {
    shipped_monument(race).or_else(|| mods.iter().find(|m| m.race == race).map(|m| m.kind))
}

fn distance(a: (u16, u16), b: (u16, u16)) -> u16 {
    a.0.abs_diff(b.0).max(a.1.abs_diff(b.1))
}

/// The monument each seat plays from, in seat order (FACTION-02-3):
///
/// 1. a seat whose label names a race owns the monument of that race nearest to it, when that
///    monument's nearest seat of the race is this seat (no distance cap: Coop_03 and Coop_19 start
///    the players 50..300 cells from theirs);
/// 2. then a seat whose label names no race owns the race monument nearest to it that no seat
///    owns, within [`UNLABELLED_REACH`];
/// 3. any other seat owns none.
///
/// Ties go to the lower cell (y, then x), so the answer does not depend on the records' order.
pub fn seat_monuments(monuments: &[MonumentAt], seats: &[SeatAt]) -> Vec<Option<MonumentAt>> {
    let mut list: Vec<MonumentAt> = monuments
        .iter()
        .copied()
        .filter(|m| race_monument(m.2))
        .collect();
    list.sort_by_key(|m| (m.1, m.0, m.2));
    let near = |from: (u16, u16), m: &MonumentAt| (distance(from, (m.0, m.1)), m.1, m.0);
    let near_seat = |from: (u16, u16), s: &SeatAt| (distance(from, (s.0, s.1)), s.1, s.0);
    let mut out: Vec<Option<MonumentAt>> = seats
        .iter()
        .map(|s| {
            let race = label_race(s.2)?;
            let mine = list
                .iter()
                .filter(|m| monument_race(m.2) == Some(race))
                .min_by_key(|m| near((s.0, s.1), m))
                .copied()?;
            let owner = seats
                .iter()
                .filter(|o| label_race(o.2) == Some(race))
                .min_by_key(|o| near_seat((mine.0, mine.1), o))?;
            (owner == s).then_some(mine)
        })
        .collect();
    for (i, s) in seats.iter().enumerate() {
        if label_race(s.2).is_some() {
            continue;
        }
        let taken: Vec<MonumentAt> = out.iter().flatten().copied().collect();
        let free = list
            .iter()
            .filter(|m| !taken.contains(m))
            .filter(|m| distance((s.0, s.1), (m.0, m.1)) <= UNLABELLED_REACH)
            .min_by_key(|m| near((s.0, s.1), m))
            .copied();
        if let Some(slot) = out.get_mut(i) {
            *slot = free;
        }
    }
    out
}

/// The re-kinds a setup asks for: `chosen[i]` is the monument kind of seat `i`'s chosen race
/// ([`monument_of_race`]); `None`, a seat without a monument and a monument already of that kind
/// change nothing.
pub fn rekind_seats(
    monuments: &[MonumentAt],
    seats: &[SeatAt],
    chosen: &[Option<u16>],
) -> Vec<Rekind> {
    seat_monuments(monuments, seats)
        .into_iter()
        .zip(chosen)
        .filter_map(|(m, want)| {
            let (m, to) = (m?, (*want)?);
            (m.2 != to && race_monument(to)).then_some(Rekind {
                x: m.0,
                y: m.1,
                from: m.2,
                to,
            })
        })
        .collect()
}

/// The re-kinds a save holds: a race monument of the save's object table (chunk `0x12`) whose
/// kind differs from the map's at the same cell (FACTION-02-4). The original's load reads the
/// table over the map (SAVE-01-09); ours rebuilds the RTS slots from the map, so the loader
/// applies these to the document first.
pub fn saved_rekinds(map: &[MonumentAt], saved: &[MonumentAt]) -> Vec<Rekind> {
    let mut out: Vec<Rekind> = map
        .iter()
        .filter(|m| race_monument(m.2))
        .filter_map(|m| {
            let s = saved
                .iter()
                .find(|s| (s.0, s.1) == (m.0, m.1) && race_monument(s.2))?;
            (s.2 != m.2).then_some(Rekind {
                x: m.0,
                y: m.1,
                from: m.2,
                to: s.2,
            })
        })
        .collect();
    out.sort_by_key(|r| (r.y, r.x));
    out.dedup();
    out
}

/// The specials of a map document: every `0x1E` record as `(x, y, kind)`.
pub fn map_monuments(doc: &sf_map::MapDocument) -> Vec<MonumentAt> {
    doc.views
        .specials
        .iter()
        .map(|s| (s.id_low, s.id_high, s.object_id()))
        .collect()
}

/// The free-game seats of a map document (MAP-01-15's seat list).
pub fn map_seats(doc: &sf_map::MapDocument) -> Vec<SeatAt> {
    doc.views
        .lightmap
        .as_ref()
        .and_then(|l| l.markers.as_ref())
        .map(|m| m.seats().iter().map(|k| (k.x, k.y, k.label_id)).collect())
        .unwrap_or_default()
}

/// Whether any start of the map plays from a race monument ([`seat_monuments`]): only then does a
/// seat's race choice change the map (FACTION-02-4; the RPG maps have none).
pub fn has_race_starts(doc: &sf_map::MapDocument) -> bool {
    seat_monuments(&map_monuments(doc), &map_seats(doc))
        .iter()
        .any(Option::is_some)
}

fn word(p: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([
        *p.get(at)?,
        *p.get(at.checked_add(1)?)?,
    ]))
}

fn put_word(p: &mut [u8], at: usize, v: u16) -> bool {
    match p.get_mut(at..at.saturating_add(2)) {
        Some(slot) if slot.len() == 2 => {
            slot.copy_from_slice(&v.to_le_bytes());
            true
        }
        _ => false,
    }
}

/// Write the re-kinds into the document: the `0x1E` records' kind words, in the chunk payload
/// (9-byte records `{x, y, kind, angle, capacity}`) and in the parsed view. Answers how many
/// records changed.
pub fn apply(doc: &mut sf_map::MapDocument, rekinds: &[Rekind]) -> usize {
    let mut changed = 0usize;
    for r in rekinds {
        for chunk in doc.chunks.iter_mut().filter(|c| c.base_id == 0x1E) {
            let p = &mut chunk.payload;
            let mut at = 0usize;
            while at + 9 <= p.len() {
                if (word(p, at), word(p, at + 2), word(p, at + 4))
                    == (Some(r.x), Some(r.y), Some(r.from))
                    && put_word(p, at + 4, r.to)
                {
                    changed += 1;
                }
                at += 9;
            }
        }
        for v in doc.views.specials.iter_mut() {
            if (v.id_low, v.id_high, v.special_type) == (r.x, r.y, r.from) {
                v.special_type = r.to;
            }
        }
    }
    changed
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const UNDEAD: u16 = 0x1000;
    const SECOND: u16 = 0x1001;

    /// A dark map like Coop_28_dark: each dark race twice, one of each beside its start.
    fn doubled_dark() -> (Vec<MonumentAt>, Vec<SeatAt>) {
        (
            vec![
                (285, 103, 0x306),
                (427, 141, 0x307),
                (365, 54, 0x308),
                (149, 388, 0x306),
                (179, 391, 0x307),
                (140, 360, 0x308),
                (181, 185, 0x309),
            ],
            vec![(432, 148, 1051), (284, 109, 1053), (371, 50, 1052)],
        )
    }

    /// A dark map like Coop_02_dark: one monument per dark race.
    fn single_dark() -> (Vec<MonumentAt>, Vec<SeatAt>) {
        (
            vec![
                (150, 381, 0x306),
                (369, 453, 0x307),
                (247, 422, 0x308),
                (239, 348, 0x309),
            ],
            vec![(146, 385, 1053), (251, 418, 1052), (363, 451, 1051)],
        )
    }

    #[test]
    fn each_seat_owns_the_monument_beside_it() {
        let (m, s) = doubled_dark();
        let own = seat_monuments(&m, &s);
        assert_eq!(
            own,
            vec![
                Some((427, 141, 0x307)),
                Some((285, 103, 0x306)),
                Some((365, 54, 0x308))
            ]
        );
        // The far set and the hero monument belong to no seat; the record order does not matter.
        let mut shuffled = m.clone();
        shuffled.reverse();
        assert_eq!(seat_monuments(&shuffled, &s), own);
    }

    #[test]
    fn a_start_far_from_its_monument_still_owns_it() {
        // Coop_03_dark: the starts stand 50..120 cells from their race's only monument.
        let m = vec![(183, 339, 0x306), (178, 259, 0x307), (192, 113, 0x308)];
        let s = vec![(133, 331, 1053), (61, 251, 1051), (86, 150, 1052)];
        let own = seat_monuments(&m, &s);
        assert_eq!(own, vec![Some(m[0]), Some(m[1]), Some(m[2])]);
    }

    #[test]
    fn a_start_named_by_its_own_text_takes_the_nearest_free_monument() {
        // A versus map with its own start names: each start takes the nearest unowned monument.
        let m = vec![(10, 10, 0x303), (12, 10, 0x305), (200, 200, 0x306)];
        let s = vec![(11, 11, 27279), (14, 11, 27280), (400, 400, 27281)];
        let own = seat_monuments(&m, &s);
        assert_eq!(own, vec![Some(m[0]), Some(m[1]), None]);
    }

    #[test]
    fn the_undead_chosen_at_one_start_rekinds_only_that_monument() {
        let (m, s) = single_dark();
        let subs = rekind_seats(&m, &s, &[Some(UNDEAD), None, None]);
        assert_eq!(
            subs,
            vec![Rekind {
                x: 150,
                y: 381,
                from: 0x306,
                to: UNDEAD
            }]
        );
        // At another start: that start's monument.
        let subs = rekind_seats(&m, &s, &[None, None, Some(UNDEAD)]);
        assert_eq!((subs[0].x, subs[0].y, subs[0].from), (369, 453, 0x307));
    }

    #[test]
    fn two_seats_with_one_race_both_take_its_kind() {
        let (m, s) = single_dark();
        let subs = rekind_seats(&m, &s, &[Some(UNDEAD), Some(UNDEAD), None]);
        assert_eq!(subs.len(), 2);
        assert!(subs.iter().all(|r| r.to == UNDEAD));
        // A shipped race chosen twice: the second seat's monument takes the first's kind, the
        // seat already of that race is left as it is.
        let subs = rekind_seats(&m, &s, &[Some(0x306), Some(0x306), None]);
        assert_eq!(subs.len(), 1);
        assert_eq!((subs[0].from, subs[0].to), (0x308, 0x306));
    }

    #[test]
    fn two_mod_races_take_two_seats() {
        let (m, s) = doubled_dark();
        let subs = rekind_seats(&m, &s, &[Some(UNDEAD), Some(SECOND), None]);
        assert_eq!(subs.len(), 2);
        assert_eq!((subs[0].x, subs[0].y, subs[0].to), (427, 141, UNDEAD));
        assert_eq!((subs[1].x, subs[1].y, subs[1].to), (285, 103, SECOND));
    }

    #[test]
    fn a_seat_without_a_monument_changes_nothing() {
        // An RPG map holds only hero monuments.
        let rpg = vec![(131, 124, 0x309), (157, 56, 0x309)];
        let seats = vec![(130, 120, 1054), (150, 60, 1055)];
        assert!(rekind_seats(&rpg, &seats, &[Some(UNDEAD), Some(UNDEAD)]).is_empty());
        // A kind that is no race monument is refused.
        let (m, s) = single_dark();
        assert!(rekind_seats(&m, &s, &[Some(0x309), Some(0x301), None]).is_empty());
    }

    #[test]
    fn a_race_maps_to_its_monument_kind() {
        let mods = [ModMonument {
            race: 7,
            kind: UNDEAD,
            label: Some(9007),
        }];
        assert_eq!(monument_of_race(1, &mods), Some(0x303));
        assert_eq!(monument_of_race(4, &mods), Some(0x308));
        assert_eq!(monument_of_race(6, &mods), Some(0x306));
        assert_eq!(monument_of_race(7, &mods), Some(UNDEAD));
        assert_eq!(monument_of_race(8, &mods), None);
        for race in 1..=6 {
            assert_eq!(monument_race(shipped_monument(race).unwrap()), Some(race));
        }
    }

    #[test]
    fn a_save_rekinds_the_map_where_its_table_differs() {
        let (m, _) = single_dark();
        let mut saved = m.clone();
        saved[1].2 = UNDEAD;
        saved.push((1, 1, 0x301));
        assert_eq!(
            saved_rekinds(&m, &saved),
            vec![Rekind {
                x: 369,
                y: 453,
                from: 0x307,
                to: UNDEAD
            }]
        );
        assert!(saved_rekinds(&m, &m).is_empty());
    }
}
