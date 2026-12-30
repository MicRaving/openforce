// SPDX-License-Identifier: GPL-3.0-or-later
//! On which map the next step of an open quest is (ours, HINTS-01-04): the line under the quest
//! book's steps and the mark in the travel window.
//!
//! The next step of a quest is its open steps (state known or active) that have no open step of
//! their own, else the quest itself; its maps are those whose scripts solve one of them. A map is
//! named only when the player has been there or holds a bind point there; when any map or any
//! step is not known, or more than three maps answer, nothing is said.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::extra_hints::{NEXT_STEP, THIS_MAP};
use crate::own_text::tr_in;
use crate::questbook::{QuestEntry, QuestbookData};

/// The most maps one line names.
pub const MAX_MAPS: usize = 3;

/// What the line and the mark are made of.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct QuestMaps {
    /// Quest to the platforms whose scripts solve it.
    pub solve: Arc<BTreeMap<u32, BTreeSet<u32>>>,
    /// The platforms the player knows, with their map names.
    pub known: BTreeMap<u32, String>,
    /// The platform being played.
    pub current: u32,
}

/// Known or active: the book's state of a quest that still asks for something.
fn open(e: &QuestEntry) -> bool {
    matches!(e.state, 2 | 3)
}

/// The quests the next step of `quest` asks for.
fn next_steps(data: &QuestbookData, quest: u32) -> Vec<u32> {
    let below: Vec<u32> = data
        .quests
        .values()
        .filter(|e| open(e) && under(data, e, quest))
        .map(|e| e.id)
        .collect();
    let leaves: Vec<u32> = below
        .iter()
        .copied()
        .filter(|&id| {
            !below
                .iter()
                .any(|o| data.quests.get(o).is_some_and(|e| e.parent == id))
        })
        .collect();
    if leaves.is_empty() {
        vec![quest]
    } else {
        leaves
    }
}

/// Whether `e` lies below `root` in the quest tree (bounded: a table that loops ends).
fn under(data: &QuestbookData, e: &QuestEntry, root: u32) -> bool {
    let mut at = e.parent;
    for _ in 0..32 {
        if at == 0 {
            return false;
        }
        if at == root {
            return true;
        }
        at = data.quests.get(&at).map_or(0, |p| p.parent);
    }
    false
}

impl QuestMaps {
    /// The platforms of the next step of `quest`; empty when nothing is to be said.
    pub fn next(&self, data: &QuestbookData, quest: u32) -> BTreeSet<u32> {
        let none = BTreeSet::new();
        if !data.quests.get(&quest).is_some_and(open) {
            return none;
        }
        let mut maps = BTreeSet::new();
        for step in next_steps(data, quest) {
            match self.solve.get(&step) {
                Some(set) if !set.is_empty() => maps.extend(set.iter().copied()),
                _ => return none,
            }
        }
        if maps.len() > MAX_MAPS || maps.iter().any(|m| !self.known.contains_key(m)) {
            return none;
        }
        maps
    }

    /// The line under the quest's steps, in the text language.
    pub fn line(&self, data: &QuestbookData, quest: u32) -> Option<String> {
        self.line_in(data, quest, sf_data::language::text_language())
    }

    /// [`Self::line`] with OpenForce's own words in `language` (the map names are the caller's).
    fn line_in(&self, data: &QuestbookData, quest: u32, language: u8) -> Option<String> {
        let maps = self.next(data, quest);
        let mut names: Vec<String> = Vec::new();
        // The map being played leads, so a quest that can be finished here says so first.
        let ordered = maps
            .iter()
            .filter(|&&m| m == self.current)
            .chain(maps.iter().filter(|&&m| m != self.current));
        for &m in ordered {
            let name = self.known.get(&m)?;
            // The map being played needs no name.
            names.push(if m == self.current {
                tr_in(THIS_MAP, language)
            } else {
                name.clone()
            });
        }
        (!names.is_empty()).then(|| tr_in(NEXT_STEP, language).replacen("{}", &names.join(", "), 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(id: u32, parent: u32, state: u8) -> QuestEntry {
        QuestEntry {
            id,
            parent,
            main: false,
            title: format!("Quest {id}"),
            text: String::new(),
            state,
            solved: u16::from(state == 4),
            order: id,
            sort: id,
        }
    }

    fn book() -> QuestbookData {
        QuestbookData::new(
            [q(1, 0, 3), q(2, 1, 4), q(3, 1, 3), q(4, 1, 0), q(9, 0, 4)],
            Default::default(),
        )
    }

    fn maps(solve: &[(u32, &[u32])]) -> QuestMaps {
        QuestMaps {
            solve: solve
                .iter()
                .map(|(q, m)| (*q, m.iter().copied().collect()))
                .collect::<BTreeMap<_, _>>()
                .into(),
            known: [(1, "Liannon"), (2, "Eloni"), (4, "Leafshade"), (5, "Shiel")]
                .into_iter()
                .map(|(p, n)| (p, n.to_string()))
                .collect(),
            current: 2,
        }
    }

    #[test]
    fn the_open_step_answers_not_the_solved_or_unstarted_ones() {
        let m = maps(&[(1, &[4]), (2, &[4]), (3, &[1]), (4, &[5])]);
        assert_eq!(m.next(&book(), 1), BTreeSet::from([1]));
        assert_eq!(m.line(&book(), 1).as_deref(), Some("Next step: Liannon"));
    }

    #[test]
    fn the_present_map_leads_without_a_name() {
        let m = maps(&[(3, &[1, 2])]);
        assert_eq!(
            m.line(&book(), 1).as_deref(),
            Some("Next step: on this map, Liannon")
        );
    }

    #[test]
    fn every_language_reads_with_a_plain_name_a_portal_label_and_both() {
        let mut m = maps(&[(3, &[1, 2])]);
        let label = "Portal in die nördlichen Windwallberge";
        m.known.insert(1, label.to_string());
        let here = [
            (0, "Nächster Schritt: ", "auf dieser Karte"),
            (1, "Next step: ", "on this map"),
            (2, "Prochaine étape : ", "sur cette carte"),
            (3, "Siguiente paso: ", "en este mapa"),
            (4, "Prossimo passo: ", "in questa mappa"),
            (5, "Следующий шаг: ", "на этой карте"),
            (6, "Następny krok: ", "na tej mapie"),
        ];
        for (language, lead, this) in here {
            let both = m.line_in(&book(), 1, language);
            assert_eq!(both, Some(format!("{lead}{this}, {label}")), "{language}");
            let mut away = m.clone();
            away.current = 9;
            away.solve = maps(&[(3, &[4])]).solve;
            let plain = away.line_in(&book(), 1, language);
            assert_eq!(plain, Some(format!("{lead}Leafshade")), "{language}");
            away.solve = maps(&[(3, &[1])]).solve;
            let portal = away.line_in(&book(), 1, language);
            assert_eq!(portal, Some(format!("{lead}{label}")), "{language}");
        }
    }

    #[test]
    fn the_longest_label_wraps_within_the_page() {
        let mut m = maps(&[(3, &[1, 2])]);
        m.known
            .insert(1, "Portal in die nördlichen Windwallberge".to_string());
        let width = |s: &str| s.chars().count() as u32 * 8;
        for language in 0..7 {
            let line = m.line_in(&book(), 1, language).unwrap();
            let rows = crate::questbook::wrap(&line, 200, &width);
            assert!(rows.len() > 1, "{rows:?}");
            assert!(rows.iter().all(|r| width(r) <= 200), "{rows:?}");
            assert_eq!(rows.join(" "), line, "broken between words only");
        }
    }

    #[test]
    fn unknown_maps_missing_answers_crowds_and_finished_quests_say_nothing() {
        let unknown = maps(&[(3, &[1, 63])]);
        assert!(unknown.line(&book(), 1).is_none());
        assert!(maps(&[(1, &[1])]).line(&book(), 1).is_none());
        assert!(maps(&[(3, &[1, 2, 4, 5])]).line(&book(), 1).is_none());
        assert_eq!(maps(&[(3, &[1, 2, 4])]).next(&book(), 1).len(), 3);
        assert!(maps(&[(9, &[1])]).line(&book(), 9).is_none());
        assert!(maps(&[]).line(&book(), 77).is_none());
    }

    #[test]
    fn a_quest_without_open_steps_is_asked_itself() {
        let mut data = book();
        data.quests.get_mut(&3).unwrap().state = 4;
        let m = maps(&[(1, &[4])]);
        assert_eq!(m.next(&data, 1), BTreeSet::from([4]));
    }
}
