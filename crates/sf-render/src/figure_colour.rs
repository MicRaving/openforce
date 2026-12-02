// SPDX-License-Identifier: GPL-3.0-or-later
//! The four meshes an ordinary figure body ships in, and which of them an owner's colour picks
//! (RTS-01-133/139). The variant itself is the sim's ([`sf_game::World::body_colour`]); this
//! module only names the file suffix the dressing appends.
//!
//! `object_figure_init.lua` registers **every body item of category 1, subcategory 13** four
//! times: `<stem>_cold` under subtype 0, variant 0 (and subtype 1, variant 0 for the female
//! mesh), `<stem>_warm` under variant 1, `<stem>_warm2` under variant 2 and `<stem>_cold2` under
//! variant 3. That subcategory is every ordinary unit body - workers, recruits, guards, militia,
//! elites, siege crews; heroes (chest 2, robe 10) and creatures are not in it. The figure's draw
//! key is the chest item, subtype = the figure's FEMALE flag (`0x800`) and the variant from
//! `0x0086DFD0`; the library has no variant past 3, and the lookup masks the variant to 0 when
//! a key is absent, so an out-of-range colour draws the `_cold` body.

/// The suffix of each variant, in the order `object_figure_init.lua` registers them.
pub const SUFFIXES: [&str; 4] = ["_cold", "_warm", "_warm2", "_cold2"];

/// The file suffix of a body variant. Variants 0..=3 are the four registered meshes; anything
/// else draws variant 0 (`_cold`), the library's masked lookup (`0x007E0FE0`).
pub fn suffix(colour: u8) -> &'static str {
    SUFFIXES
        .get(usize::from(colour))
        .copied()
        .unwrap_or(SUFFIXES[0])
}

/// The variant the original's network-lobby player classes take (`+0x185` = 1 or 2,
/// `0x0086DFD0`): the owner's **place** in the view's twelve-slot colour list (`+0xAC`), where
/// place 1 answers 2 and place 2 answers 3 and any other place its own number. The list's
/// entries are inserted per clan into the windows 0..4, 4..8, 8..10, 10..12
/// (`CDrwGameView_helper_1`, `0x007D7010`), the twelve `DrwSetPlayerColor` slots. A place of -1
/// (the owner is not in the list) is not a variant; the library falls back to 0.
///
/// Not taken by our model: our world carries class 3 (the word a load writes, `0x006A2F40`), so
/// every owner goes through the clan byte ([`sf_game::World::body_colour`]). Kept here so the
/// engine's rule is complete and tested for the multiplayer path a later lobby model needs.
pub fn lobby_place_variant(place: i32) -> i32 {
    match place {
        1 => 2,
        2 => 3,
        other => other,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// The four variants name the four files `object_figure_init.lua` registers, and a byte past
    /// 3 falls back to the `_cold` body (the library's masked lookup).
    #[test]
    fn the_variants_name_the_four_registered_meshes() {
        assert_eq!(suffix(0), "_cold");
        assert_eq!(suffix(1), "_warm");
        assert_eq!(suffix(2), "_warm2");
        assert_eq!(suffix(3), "_cold2");
        assert_eq!(suffix(4), "_cold");
        assert_eq!(suffix(0xFF), "_cold");
    }

    /// The lobby's place mapping (`0x0086DFD0`): place 1 -> 2, place 2 -> 3, any other its own
    /// number, and -1 (not listed) stays -1.
    #[test]
    fn the_lobby_place_picks_its_variant() {
        assert_eq!(lobby_place_variant(0), 0);
        assert_eq!(lobby_place_variant(1), 2);
        assert_eq!(lobby_place_variant(2), 3);
        assert_eq!(lobby_place_variant(3), 3);
        assert_eq!(lobby_place_variant(11), 11);
        assert_eq!(lobby_place_variant(-1), -1);
    }
}
