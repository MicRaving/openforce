// SPDX-License-Identifier: GPL-3.0-or-later
//! The lead's approvals of 2026-12-27 (FACE-02-72): a head may keep exactly the named gate or
//! check finding that was seen in its picture; no limit is widened. Columns: head, gate, reason.

/// The reason every row in [`APPROVALS`] carries.
pub const SEEN: &str = "seen by the lead 2026-12-27";

/// `(head, gate, reason)`: only the exact pair is approved; any other finding still fails.
pub const APPROVALS: &[(&str, &str, &str)] = &[
    // Item 7, accepted by picture.
    ("figure_elf_ranger_ghost", "mouth-opening", SEEN),
    ("figure_elf_ranger_ghost", "rest", SEEN),
    ("figure_hero_female_head_blacktail2", "mouth-area", SEEN),
    (
        "figure_hero_female_head_blondlonghair",
        "mouth-opening",
        SEEN,
    ),
    ("figure_elf_worker_advanced_cold2", "mouth-area", SEEN),
    ("figure_elf_worker_advanced_cold2", "rest", SEEN),
    // Findings accepted.
    ("figure_dwarf_demolisher_cold2", "rest", SEEN),
    ("figure_dwarf_clan_halite_chief", "rest", SEEN),
    ("figure_boss_rohen", "open", SEEN),
    ("figure_boss_rohan_undead", "open", SEEN),
    ("figure_hero_male_head_stern_grey", "open", SEEN),
    ("figure_human_mentalist_cold_ghost", "open", SEEN),
];

/// The reason `gate` is approved for `head`, if it is.
pub fn reason(head: &str, gate: &str) -> Option<&'static str> {
    APPROVALS
        .iter()
        .find(|(h, g, _)| *h == head && *g == gate)
        .map(|(_, _, r)| *r)
}

/// Whether `gate` is approved for `head`.
pub fn approved(head: &str, gate: &str) -> bool {
    reason(head, gate).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_named_pair_is_approved() {
        assert!(approved("figure_elf_ranger_ghost", "mouth-opening"));
        assert!(!approved("figure_elf_ranger_ghost", "eye-white"));
        assert!(!approved("figure_hero_male_head_darkhair", "eye-white"));
        assert_eq!(
            reason("figure_boss_rohen", "open"),
            Some("seen by the lead 2026-12-27")
        );
    }
}
