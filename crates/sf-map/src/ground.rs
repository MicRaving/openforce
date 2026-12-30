// SPDX-License-Identifier: GPL-3.0-or-later
//! What a landscape texture shows, for whoever walks on it (ours, `docs/spec/TRACES-01.md`
//! TRACES-01-2): the one table behind the sound of a step and the footprint it leaves.

use std::collections::BTreeMap;

/// What a walker treads on, by the picture of the landscape texture under it. The grounds that
/// take a footprint come last, so an even mix goes to them ([`Ground::of_mix`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ground {
    Grass,
    Gravel,
    Stone,
    /// Bare soil that is hard: cracked, stony or full of roots.
    Earth,
    /// Bare soil that is soft or loose.
    Mud,
    Sand,
    Snow,
}

impl Ground {
    /// The ground of a landscape texture number. Ours: read off the pictures (the `...D` files; the
    /// plain ones are little more than a colour). The data has no such column, and the textures'
    /// names are wrong as often as right: 57 "desert" is gravel, 103 "sand" is paving. A mixed
    /// picture is what most of it shows. A number that is not listed is rock or paving.
    pub fn of_landscape(number: u8) -> Ground {
        match number {
            2..=6 | 15 | 33 | 59 | 61 | 65..=67 | 70 | 72 | 73 | 77 | 80 | 85 => Ground::Grass,
            102 | 108 | 110 | 111 | 114 => Ground::Grass,
            19..=21 | 94..=98 | 113 | 115 => Ground::Snow,
            49 | 58 | 63 | 64 => Ground::Sand,
            54 | 89 | 99 => Ground::Mud,
            22 | 25 | 26 | 35 | 56 | 74 | 76 | 78 | 79 | 100 => Ground::Earth,
            106 | 107 | 116..=118 => Ground::Earth,
            9 | 13 | 14 | 17 | 24 | 27 | 29 | 30 | 34 | 55 | 75 => Ground::Gravel,
            _ => Ground::Stone,
        }
    }

    /// The ground most of a mix of `(landscape number, weight)` shows, and its share of the mix
    /// (0..=1). `None` for a mix without a texture.
    pub fn of_mix(mix: impl IntoIterator<Item = (u8, f32)>) -> Option<(Ground, f32)> {
        let mut shares: BTreeMap<Ground, f32> = BTreeMap::new();
        let mut total = 0.0;
        for (number, weight) in mix {
            *shares.entry(Ground::of_landscape(number)).or_default() += weight;
            total += weight;
        }
        shares
            .into_iter()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|_| total > 0.0)
            .map(|(ground, share)| (ground, share / total))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ground_is_what_most_of_its_picture_shows() {
        // Rock, paving and grass with patches of snow are not snow; packed earth is not sand.
        for (number, ground) in [
            (16, Ground::Stone),
            (28, Ground::Stone),
            (57, Ground::Stone),
            (60, Ground::Stone),
            (68, Ground::Stone),
            (103, Ground::Stone),
            (108, Ground::Grass),
            (110, Ground::Grass),
            (114, Ground::Grass),
            (76, Ground::Earth),
            (100, Ground::Earth),
            (116, Ground::Earth),
            (19, Ground::Snow),
            (113, Ground::Snow),
            (115, Ground::Snow),
            (58, Ground::Sand),
            (89, Ground::Mud),
            (99, Ground::Mud),
        ] {
            assert_eq!(Ground::of_landscape(number), ground, "{number}");
        }
    }

    #[test]
    fn a_mix_is_what_most_of_it_shows() {
        // Two snow pictures (19, 97) outweigh the larger grass (2).
        let (ground, share) = Ground::of_mix([(2, 0.4), (19, 0.3), (97, 0.3)]).unzip();
        assert_eq!(ground, Some(Ground::Snow));
        assert!(share.is_some_and(|s| (s - 0.6).abs() < 1e-6));
        let even = Ground::of_mix([(19, 0.5), (2, 0.5)]);
        assert_eq!(
            even,
            Some((Ground::Snow, 0.5)),
            "an even mix takes the print"
        );
        assert_eq!(Ground::of_mix([]), None);
    }
}
