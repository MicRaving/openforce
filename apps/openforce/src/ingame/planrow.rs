// SPDX-License-Identifier: GPL-3.0-or-later
//! The pages of a worker's plan row (O-F10, UI-01-127).
//!
//! The original's building window shows eight plans at a time (`btnBuilding0..7`, built by
//! 0x009A2A00) and turns the rest in through a navigator of two arrows and a page number at
//! (604, 196) of the bottom panel. These helpers are the pure rule; [`super::GameUi`] keeps the
//! page and draws the arrows.

use sf_ui::rtspanel::{gap_button, RtsAction, RtsButton};

/// Plans one page shows; the engine's building row is eight buttons (`btnBuilding0..7`,
/// 0x009A2A00) with the navigator beside them.
pub(crate) const PLAN_PAGE: usize = 8;

/// A button outside the pager: the row's fixed tail. The monument's Abandon button sits at the
/// row's place 9 (`<Ctrl>btnRelease` at x 647, 0x00A4AEE0, UI-01-118) and the building's destroy
/// button at the same place (0x00A49760); neither is one of the eight paged places, and both keep
/// their place on every page.
fn is_tail(action: &RtsAction) -> bool {
    matches!(
        action,
        RtsAction::ReleaseMonument | RtsAction::DestroyBuilding
    )
}

/// How many of the row's entries the pager turns: the row without its fixed tail (the gaps
/// `place_release` fills in stay inside the head, at their places).
pub(crate) fn head_len(buttons: &[RtsButton]) -> usize {
    buttons
        .iter()
        .rposition(|b| !is_tail(&b.action))
        .map_or(0, |i| i + 1)
}

/// How many real commands the row's head holds (the gaps of a short monument row are places, not
/// commands).
fn head_commands(buttons: &[RtsButton]) -> usize {
    buttons
        .iter()
        .take(head_len(buttons))
        .filter(|b| !matches!(b.action, RtsAction::Gap))
        .count()
}

/// Whether a command row needs more than one page: more real commands than the eight places
/// (UI-01-98: the engine's building window pages its row through the `<>navBuilding` navigator).
/// The row's fixed tail does not count - the Abandon/destroy button is not a paged place.
pub(crate) fn needs_pages(buttons: &[RtsButton]) -> bool {
    head_commands(buttons) > PLAN_PAGE
}

/// Whether two rows show the same plans in the same order (the plan kind of each button): a row
/// whose plans are the same is the same row, whatever its faces say (stock, a refusal). A rebuilt
/// row - another worker or race, a plan learned or given - is a different one and starts on its
/// first page ([`super::GameUi`]'s rule, buildq20).
pub(crate) fn same_plans(a: &[RtsButton], b: &[RtsButton]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| match (a.action, b.action) {
            (RtsAction::Place(x), RtsAction::Place(y)) => x == y,
            _ => std::mem::discriminant(&a.action) == std::mem::discriminant(&b.action),
        })
}

/// How many pages a head of `len` buttons takes.
pub(super) fn page_count(len: usize) -> usize {
    len.div_ceil(PLAN_PAGE)
}

/// How many pages a row's head takes.
pub(super) fn pages(buttons: &[RtsButton]) -> usize {
    page_count(head_len(buttons))
}

/// The buttons a page shows: its eight places of the row's head, a gap place, then the fixed tail
/// at the row's place 9 (where the engine draws `<Ctrl>btnRelease` / the destroy button,
/// 0x00A4AEE0 / 0x00A49760) - so the Abandon button never moves and never needs a page of its
/// own.
pub(super) fn page_of(all: &[RtsButton], page: usize) -> Vec<RtsButton> {
    let head = head_len(all);
    let from = page.saturating_mul(PLAN_PAGE);
    let mut out: Vec<RtsButton> = all
        .get(from..from.saturating_add(PLAN_PAGE).min(head))
        .unwrap_or_default()
        .to_vec();
    if head < all.len() {
        // The eight paged places, the navigator's place 8, then the tail at place 9.
        out.resize(PLAN_PAGE + 1, gap_button());
        out.extend(all.get(head..).unwrap_or_default().iter().cloned());
    }
    out
}

/// The page after a turn of `dir`, kept inside the row's pages.
pub(super) fn turned(buttons: &[RtsButton], page: usize, dir: i32) -> usize {
    let last = pages(buttons).saturating_sub(1);
    let now = i64::try_from(page).unwrap_or(0) + i64::from(dir);
    usize::try_from(now.clamp(0, i64::try_from(last).unwrap_or(0))).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plans(n: u8) -> Vec<RtsButton> {
        (0..n)
            .map(|kind| RtsButton {
                portrait: None,
                icon: None,
                action_icon: None,
                caption: String::new(),
                tip: String::new(),
                alerts: Vec::new(),
                enabled: true,
                ext: None,
                count: None,
                action: RtsAction::Place(kind),
            })
            .collect()
    }

    #[test]
    fn eight_plans_are_one_page_and_an_eleventh_opens_a_second() {
        // The starter kit's seven buildings and a full page of eight need no navigator; the 9th
        // plan and the tutorial's 11th (the Temple of Light) do.
        assert!(!needs_pages(&plans(7)));
        assert!(!needs_pages(&plans(8)));
        assert!(needs_pages(&plans(9)));
        assert!(needs_pages(&plans(11)));
        assert_eq!(page_count(8), 1);
        assert_eq!(page_count(11), 2);
    }

    #[test]
    fn a_page_holds_eight_and_the_last_the_rest() {
        let all = plans(11);
        let first = page_of(&all, 0);
        let second = page_of(&all, 1);
        assert_eq!(first.len(), 8);
        assert_eq!(second.len(), 3);
        assert_eq!(second.first().map(|b| b.action), Some(RtsAction::Place(8)));
        assert!(page_of(&all, 2).is_empty());
    }

    #[test]
    fn a_turn_stops_at_both_ends() {
        let all = plans(11);
        assert_eq!(turned(&all, 0, -1), 0);
        assert_eq!(turned(&all, 0, 1), 1);
        assert_eq!(turned(&all, 1, 1), 1);
        assert_eq!(turned(&all, 1, -1), 0);
    }

    /// A command row that is not all plans is paged too (UI-01-98: the engine's building window
    /// pages *its* row, whatever the commands are): the places are what page, gaps included.
    #[test]
    fn a_command_row_of_more_than_eight_is_paged_like_a_plan_row() {
        let mut row = plans(10);
        if let Some(b) = row.get_mut(3) {
            b.action = RtsAction::Gap;
        }
        assert!(needs_pages(&row), "ten places, one of them a gap");
        assert_eq!(pages(&row), 2);
        let second = page_of(&row, 1);
        assert_eq!(second.len(), 2);
    }

    /// The monument's Abandon button (place 9, 0x00A4AEE0) is outside the pager: it neither opens
    /// a page of its own nor moves off its place when the row before it pages.
    #[test]
    fn the_abandon_button_keeps_its_place_on_every_page() {
        let mut row = plans(9); // worker + eight units
        row.resize(9, gap_button());
        row.push(RtsButton {
            action: RtsAction::ReleaseMonument,
            ..gap_button()
        });
        // Nine real commands (> 8) with the tail: the row pages by its nine made places.
        assert_eq!(head_len(&row), 9);
        assert!(needs_pages(&row));
        assert_eq!(pages(&row), 2);
        let first = page_of(&row, 0);
        assert_eq!(
            first.len(),
            10,
            "eight places, a gap place and the Abandon button"
        );
        assert_eq!(
            first.get(9).map(|b| b.action),
            Some(RtsAction::ReleaseMonument)
        );
        let second = page_of(&row, 1);
        assert_eq!(second.first().map(|b| b.action), Some(RtsAction::Place(8)));
        assert_eq!(
            second.get(9).map(|b| b.action),
            Some(RtsAction::ReleaseMonument)
        );
        // Only the tail (a short monument row: one worker, the gaps, the release) never pages.
        let mut short = plans(1);
        short.resize(9, gap_button());
        short.push(RtsButton {
            action: RtsAction::ReleaseMonument,
            ..gap_button()
        });
        assert!(!needs_pages(&short));
        assert_eq!(page_of(&short, 0).len(), 10, "one page keeps the whole row");
    }

    /// buildq20: the same plans in the same order are the same row (the page stays), a rebuilt row
    /// is another one (it starts on its first page). The faces do not matter.
    #[test]
    fn the_same_plans_are_the_same_row() {
        let a = plans(9);
        let mut b = plans(9);
        assert!(same_plans(&a, &b));
        // Stock and refusals change the faces, not the order: still the same row.
        if let Some(x) = b.get_mut(2) {
            x.enabled = false;
            x.tip = "wood: 10/50".into();
        }
        assert!(same_plans(&a, &b), "a changed face is not another row");
        // A plan added or taken away is another row.
        b.push(plans(1).remove(0));
        assert!(!same_plans(&a, &b), "ten plans are another row");
        // Another race's row: the same length, one kind different at a cell.
        let mut other = plans(9);
        if let Some(x) = other.get_mut(4) {
            x.action = RtsAction::Place(200);
        }
        assert!(
            !same_plans(&a, &other),
            "another plan at a cell is another row"
        );
        // A row that is not plans at all is only "the same" as itself.
        let mut e = plans(9);
        if let Some(x) = e.get_mut(0) {
            x.action = RtsAction::Gap;
        }
        assert!(same_plans(&e, &e));
        assert!(!same_plans(&e, &plans(9)));
    }
}
